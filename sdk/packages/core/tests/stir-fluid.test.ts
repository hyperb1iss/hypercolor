import { describe, expect, test } from 'bun:test'

import type { FlowSettings, FluidTank } from '../../../src/effects/stir/fluid'
import {
    cellIndex,
    createFluidTank,
    divergenceRms,
    injectDye,
    kineticEnergy,
    project,
    shadeDye,
    stepFluid,
    stirVelocity,
    totalDye,
} from '../../../src/effects/stir/fluid'

const W = 64
const H = 48
const STEP = 1 / 60
/**
 * These tests step the sim for tens of simulated seconds; a loaded machine can
 * stretch that past the default timeout without anything being wrong.
 */
const SIM_TIMEOUT_MS = 60_000

const HELD: FlowSettings = { drag: 0, fade: 0, fadeFloor: 0, iterations: 20, vorticity: 0 }

/** A fully saturated hue wheel: red, then around through green and blue. */
function wheel(bins = 360): Float32Array {
    const out = new Float32Array(bins * 3)
    for (let i = 0; i < bins; i++) {
        const sector = (i / bins) * 6
        const f = sector - Math.floor(sector)
        const rgb = [
            [1, f, 0],
            [1 - f, 1, 0],
            [0, 1, f],
            [0, 1 - f, 1],
            [f, 0, 1],
            [1, 0, 1 - f],
        ][Math.floor(sector)]
        out.set(rgb, i * 3)
    }
    return out
}

function fillVelocity(tank: FluidTank, field: (x: number, y: number) => [number, number]): void {
    for (let j = 1; j <= tank.height; j++) {
        for (let i = 1; i <= tank.width; i++) {
            const [u, v] = field((i - 0.5) / tank.width, (j - 0.5) / tank.height)
            tank.u[cellIndex(tank, i, j)] = u
            tank.v[cellIndex(tank, i, j)] = v
        }
    }
}

function maxSpeed(tank: FluidTank): number {
    let fastest = 0
    for (let k = 0; k < tank.u.length; k++) fastest = Math.max(fastest, Math.hypot(tank.u[k], tank.v[k]))
    return fastest
}

function hueDegrees(r: number, g: number, b: number): number {
    const max = Math.max(r, g, b)
    const span = max - Math.min(r, g, b)
    if (span === 0) return 0
    const sector = max === r ? (g - b) / span : max === g ? 2 + (b - r) / span : 4 + (r - g) / span
    return (((sector * 60) % 360) + 360) % 360
}

/** A pure gradient field: all of it is divergence, so none of it should survive projection. */
function squeezeTank(): FluidTank {
    const tank = createFluidTank(W, H)
    fillVelocity(tank, (x, y) => [
        -Math.PI * Math.sin(Math.PI * x) * Math.cos(Math.PI * y),
        -Math.PI * Math.cos(Math.PI * x) * Math.sin(Math.PI * y),
    ])
    return tank
}

describe('stir fluid projection', () => {
    test(
        'a converged solve leaves the flow incompressible',
        () => {
            const tank = squeezeTank()
            const energyBefore = kineticEnergy(tank)
            const divergenceBefore = divergenceRms(tank)
            project(tank, 400)
            expect(divergenceRms(tank)).toBeLessThan(divergenceBefore * 0.05)
            expect(kineticEnergy(tank)).toBeLessThan(energyBefore * 0.03)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'the per-step sweep budget keeps shrinking divergence step after step',
        () => {
            const tank = squeezeTank()
            const energyBefore = kineticEnergy(tank)
            let divergence = divergenceRms(tank)
            for (let step = 0; step < 4; step++) {
                // stepFluid projects twice per step.
                project(tank, 20)
                project(tank, 20)
                const next = divergenceRms(tank)
                expect(next).toBeLessThan(divergence)
                divergence = next
            }
            expect(kineticEnergy(tank)).toBeLessThan(energyBefore * 0.05)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'keeps swirling flow that already meets the walls',
        () => {
            const swirl = createFluidTank(W, H)
            fillVelocity(swirl, (x, y) => {
                const sx = Math.sin(Math.PI * x)
                const sy = Math.sin(Math.PI * y)
                return [sx * sx * 2 * sy * Math.cos(Math.PI * y), -sy * sy * 2 * sx * Math.cos(Math.PI * x)]
            })
            const swirlBefore = kineticEnergy(swirl)
            project(swirl, 20)
            expect(kineticEnergy(swirl)).toBeGreaterThan(swirlBefore * 0.95)
            expect(kineticEnergy(swirl)).toBeLessThanOrEqual(swirlBefore)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'never adds energy when applied again',
        () => {
            // A jet against the bottom wall is the shape a pad tap makes.
            const tank = createFluidTank(W, H)
            stirVelocity(tank, 20, 43, 3, 0, -40, 0.85)
            let previous = kineticEnergy(tank)
            for (let pass = 0; pass < 8; pass++) {
                project(tank, 20)
                const energy = kineticEnergy(tank)
                expect(energy).toBeLessThanOrEqual(previous * 1.0001)
                previous = energy
            }
        },
        SIM_TIMEOUT_MS,
    )
})

describe('stir fluid energy', () => {
    test(
        'stays bounded under sustained stirring at full swirl, and drag alone settles it',
        () => {
            const tank = createFluidTank(W, H)
            const wild: FlowSettings = { drag: 0.15, fade: 0, fadeFloor: 0, iterations: 20, vorticity: 9 }
            const stirSpeed = 90
            let peak = 0
            for (let n = 0; n < 900; n++) {
                const angle = n * 0.05
                const x = W / 2 + Math.cos(angle) * 18
                const y = H / 2 + Math.sin(angle) * 14
                stirVelocity(tank, x, y, 5, -Math.sin(angle) * stirSpeed, Math.cos(angle) * stirSpeed, 0.4)
                stepFluid(tank, STEP, wild)
                peak = Math.max(peak, maxSpeed(tank))
            }
            expect(Number.isFinite(kineticEnergy(tank))).toBe(true)
            expect(peak).toBeLessThan(stirSpeed * 2)

            // Confinement feeds eddies, so settling is drag's job once it fades;
            // this is the default Swirl's drag with confinement switched off.
            const stirred = kineticEnergy(tank)
            for (let n = 0; n < 60 * 20; n++) stepFluid(tank, STEP, { ...wild, drag: 0.555, vorticity: 0 })
            expect(kineticEnergy(tank)).toBeLessThan(stirred * 0.01)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'confinement keeps a vortex spinning longer than plain advection',
        () => {
            const vortex = (): FluidTank => {
                const tank = createFluidTank(W, H)
                fillVelocity(tank, (x, y) => {
                    const dx = (x - 0.5) * W
                    const dy = (y - 0.5) * H
                    const swirl = 20 * Math.exp(-(dx * dx + dy * dy) / 40)
                    return [-dy * swirl * 0.2, dx * swirl * 0.2]
                })
                return tank
            }
            const loose = vortex()
            const confined = vortex()
            for (let n = 0; n < 120; n++) {
                stepFluid(loose, STEP, HELD)
                stepFluid(confined, STEP, { ...HELD, vorticity: 5 })
            }
            expect(kineticEnergy(confined)).toBeGreaterThan(kineticEnergy(loose) * 1.05)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'survives a stalled frame stepped at the largest substep',
        () => {
            const tank = createFluidTank(W, H)
            stirVelocity(tank, 32, 24, 4, 120, -80, 1)
            for (let n = 0; n < 120; n++) stepFluid(tank, 1 / 30, { ...HELD, drag: 0.15, vorticity: 9 })
            expect(Number.isFinite(kineticEnergy(tank))).toBe(true)
            expect(maxSpeed(tank)).toBeLessThan(150)
        },
        SIM_TIMEOUT_MS,
    )
})

describe('stir fluid dye', () => {
    test(
        'transport conserves dye when nothing fades',
        () => {
            const tank = createFluidTank(W, H)
            injectDye(tank, 12, 40, 3, 1.5, 0, 0.9)
            injectDye(tank, 50, 10, 3, 1.2, Math.PI, 0.9)
            const before = totalDye(tank)
            for (let n = 0; n < 600; n++) {
                const angle = n * 0.03
                stirVelocity(tank, W / 2 + Math.cos(angle) * 15, H / 2 + Math.sin(angle) * 10, 4, 60, -30, 0.3)
                stepFluid(tank, STEP, { ...HELD, drag: 0.2, vorticity: 5 })
            }
            expect(Math.abs(totalDye(tank) - before) / before).toBeLessThan(1e-3)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'fades to exactly clear, so the tank goes fully transparent',
        () => {
            const tank = createFluidTank(W, H)
            injectDye(tank, 32, 24, 4, 2, 1, 1)
            stirVelocity(tank, 32, 24, 4, 30, 10, 1)
            for (let n = 0; n < 60 * 20; n++)
                stepFluid(tank, STEP, { ...HELD, drag: 0.5, fade: 0.25, fadeFloor: 0.012 })
            expect(totalDye(tank)).toBe(0)

            const out = new Uint8ClampedArray(W * H * 4).fill(255)
            expect(shadeDye(tank, wheel(), out, 0.8)).toBe(0)
            expect(out.every((byte) => byte === 0)).toBe(true)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'an untouched tank shades fully transparent, even while the water moves',
        () => {
            const tank = createFluidTank(W, H)
            stirVelocity(tank, 32, 24, 6, 50, 0, 1)
            for (let n = 0; n < 30; n++) stepFluid(tank, STEP, HELD)

            const out = new Uint8ClampedArray(W * H * 4).fill(7)
            expect(shadeDye(tank, wheel(), out, 0.8)).toBe(0)
            expect(out.every((byte) => byte === 0)).toBe(true)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'neighboring hues mix to the hue between them at full saturation',
        () => {
            const tank = createFluidTank(W, H)
            const purple = (285 / 180) * Math.PI
            const pink = (335 / 180) * Math.PI
            injectDye(tank, 32, 24, 3, 1, purple, 1)
            injectDye(tank, 32, 24, 3, 1, pink, 0.5)

            const out = new Uint8ClampedArray(W * H * 4)
            shadeDye(tank, wheel(), out, 1)
            const o = ((24 - 1) * W + (32 - 1)) * 4
            const [r, g, b, a] = out.subarray(o, o + 4)
            expect(a).toBeGreaterThan(0)
            expect(Math.min(r, g, b)).toBe(0)
            const hue = hueDegrees(r, g, b)
            expect(hue).toBeGreaterThan(295)
            expect(hue).toBeLessThan(325)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'complementary dyes never shade grey where they meet',
        () => {
            const tank = createFluidTank(W, H)
            injectDye(tank, 24, 24, 5, 1.5, 0, 1)
            injectDye(tank, 40, 24, 5, 1.5, Math.PI, 1)
            for (let n = 0; n < 240; n++) {
                stirVelocity(tank, 24, 24, 4, 25, 8, 0.2)
                stirVelocity(tank, 40, 24, 4, -25, -8, 0.2)
                stepFluid(tank, STEP, { ...HELD, drag: 0.3, vorticity: 5 })
            }

            const out = new Uint8ClampedArray(W * H * 4)
            expect(shadeDye(tank, wheel(), out, 1)).toBeGreaterThan(0)
            for (let o = 0; o < out.length; o += 4) {
                if (out[o + 3] === 0) continue
                const max = Math.max(out[o], out[o + 1], out[o + 2])
                const min = Math.min(out[o], out[o + 1], out[o + 2])
                // The LED whiteness ratio: a vivid pixel keeps one channel near zero.
                expect(min / max).toBeLessThan(0.3)
            }
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'opposite hues that cancel dim their seam instead of shading at full strength',
        () => {
            const single = createFluidTank(W, H)
            injectDye(single, 32, 24, 3, 1, 0, 1)
            const seam = createFluidTank(W, H)
            injectDye(seam, 32, 24, 3, 1, 0, 1)
            injectDye(seam, 32, 24, 3, 1, Math.PI, 0.45)

            const alphaAt = (tank: FluidTank): number => {
                const out = new Uint8ClampedArray(W * H * 4)
                shadeDye(tank, wheel(), out, 1)
                return out[((24 - 1) * W + (32 - 1)) * 4 + 3]
            }
            const k = cellIndex(seam, 32, 24)
            expect(seam.dye[k]).toBeCloseTo(single.dye[cellIndex(single, 32, 24)], 6)
            expect(alphaAt(seam)).toBeLessThan(alphaAt(single) * 0.6)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'dyes that cancel exactly stay clear rather than shading a default hue',
        () => {
            const tank = createFluidTank(W, H)
            const k = cellIndex(tank, 10, 10)
            tank.dye[k] = 1
            const out = new Uint8ClampedArray(W * H * 4).fill(3)
            expect(shadeDye(tank, wheel(), out, 1)).toBe(0)
            expect(out.every((byte) => byte === 0)).toBe(true)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'a light touch recolors dense dye without thinning it',
        () => {
            const tank = createFluidTank(W, H)
            injectDye(tank, 32, 24, 3, 2, 0, 1)
            const k = cellIndex(tank, 32, 24)
            const dense = tank.dye[k]
            injectDye(tank, 32, 24, 3, 0.5, Math.PI / 2, 0.5)
            expect(tank.dye[k]).toBeCloseTo(dense, 6)
            expect(Math.atan2(tank.hueY[k], tank.hueX[k])).toBeGreaterThan(0.3)
        },
        SIM_TIMEOUT_MS,
    )
})
