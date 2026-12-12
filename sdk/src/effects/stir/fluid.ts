/**
 * A coarse stable-fluids tank in the style of Stam's "Real-Time Fluid
 * Dynamics for Games": semi-Lagrangian advection, a pressure projection that
 * keeps the flow incompressible, and vorticity confinement so curls survive
 * a grid this coarse instead of smearing out in a few frames.
 *
 * The grid is cell-centered and wrapped in one ring of wall cells. Units are
 * cells and seconds: a velocity of 10 moves dye ten cells per second.
 *
 * Dye travels as density plus a density-weighted hue vector: every unit of
 * dye carries the unit vector of its hue angle. Every transport step
 * (bilinear advection, uniform fading, the mass correction) applies the
 * same nonnegative weights to all three fields, so a cell's hue is always
 * the circular mean of the dyes that reached it. Shading reads only the
 * direction of that mean and renders it at full chroma, so purple meeting
 * pink mixes to magenta, and dyes from opposite sides of the wheel meet at
 * a soft, darker seam between two saturated colors rather than averaging
 * to the grey or brown an RGB mix would give.
 *
 * Everything here works on preallocated typed arrays and allocates nothing
 * per step.
 */

export interface FluidTank {
    /** Interior cells across. */
    readonly width: number
    /** Interior cells down. */
    readonly height: number
    /** Row stride including the wall ring, `width + 2`. */
    readonly stride: number
    /** Horizontal velocity, cells per second. */
    readonly u: Float32Array
    /** Vertical velocity, cells per second, positive downward. */
    readonly v: Float32Array
    /** Dye density, 0 where the tank is clear. */
    readonly dye: Float32Array
    /** Dye density times the cosine of its hue angle. */
    readonly hueX: Float32Array
    /** Dye density times the sine of its hue angle. */
    readonly hueY: Float32Array
    // Solver state and advection sources, reused on every step.
    readonly prevU: Float32Array
    readonly prevV: Float32Array
    readonly prevDye: Float32Array
    readonly prevHueX: Float32Array
    readonly prevHueY: Float32Array
    readonly pressure: Float32Array
    readonly divergence: Float32Array
    readonly curl: Float32Array
    /** Reciprocal of each cell's count of interior neighbors, for the wall-aware pressure stencil. */
    readonly neighborWeight: Float32Array
}

export interface FlowSettings {
    /** Vorticity confinement strength; 0 lets curls decay on their own. */
    vorticity: number
    /** Velocity damping rate per second. */
    drag: number
    /** Exponential dye loss rate per second. */
    fade: number
    /**
     * Dye density lost linearly per second on top of `fade`, so faint
     * residue reaches exactly zero and the tank goes fully transparent
     * instead of trailing an endless exponential tail.
     */
    fadeFloor: number
    /** Pressure solver sweeps per projection. */
    iterations: number
}

/** Density below which a cell counts as clear. */
export const CLEAR_DYE = 1e-4

/**
 * Over-relaxation for the pressure sweeps. Plain Gauss-Seidel barely moves
 * the long wavelengths in a couple dozen sweeps; over-relaxing converges
 * them several times faster at the same per-sweep cost.
 */
const SOR_OMEGA = 1.8

/** Largest splat radius in cells, which caps the cost of any one injection. */
const MAX_SPLAT_RADIUS = 8

/**
 * How fast shaded intensity saturates with density: dye at density
 * `1 / DENSITY_KNEE` shades at about 63 percent, and piled-up dye eases
 * toward full instead of clipping.
 */
const DENSITY_KNEE = 2

/**
 * Where nearly opposite hues meet, their mean vector shrinks toward zero and
 * its direction flips from one cell to the next. Shading dims that seam
 * toward this floor instead, so complementary plumes meet at a soft, darker
 * boundary, like two inks that will not mix, rather than a blocky hue flip.
 */
const SEAM_FLOOR = 0.25
/** Mean-vector length at and above which a cell shades at full strength. */
const SEAM_COHERENCE = 0.5

const TURN = Math.PI * 2

export function createFluidTank(width: number, height: number): FluidTank {
    const w = Math.max(2, Math.floor(width))
    const h = Math.max(2, Math.floor(height))
    const size = (w + 2) * (h + 2)
    const neighborWeight = new Float32Array(size)
    for (let j = 1; j <= h; j++) {
        for (let i = 1; i <= w; i++) {
            const neighbors = (i > 1 ? 1 : 0) + (i < w ? 1 : 0) + (j > 1 ? 1 : 0) + (j < h ? 1 : 0)
            neighborWeight[i + j * (w + 2)] = 1 / neighbors
        }
    }
    return {
        curl: new Float32Array(size),
        divergence: new Float32Array(size),
        dye: new Float32Array(size),
        height: h,
        hueX: new Float32Array(size),
        hueY: new Float32Array(size),
        neighborWeight,
        pressure: new Float32Array(size),
        prevDye: new Float32Array(size),
        prevHueX: new Float32Array(size),
        prevHueY: new Float32Array(size),
        prevU: new Float32Array(size),
        prevV: new Float32Array(size),
        stride: w + 2,
        u: new Float32Array(size),
        v: new Float32Array(size),
        width: w,
    }
}

/** Index of cell (i, j), where interior cells run 1..width and 1..height. */
export function cellIndex(tank: FluidTank, i: number, j: number): number {
    return i + j * tank.stride
}

/**
 * Fill the wall ring from the interior. Mode 1 mirrors horizontal velocity
 * at the side walls and mode 2 mirrors vertical velocity at the top and
 * bottom, so nothing flows through a wall; mode 0 copies the edge value,
 * which keeps scalars from leaking or piling up there.
 */
function setWalls(tank: FluidTank, mode: 0 | 1 | 2, field: Float32Array): void {
    const w = tank.width
    const h = tank.height
    const s = tank.stride
    const bottom = (h + 1) * s
    for (let i = 1; i <= w; i++) {
        const top = field[i + s]
        const low = field[i + h * s]
        field[i] = mode === 2 ? -top : top
        field[i + bottom] = mode === 2 ? -low : low
    }
    for (let j = 1; j <= h; j++) {
        const row = j * s
        const left = field[row + 1]
        const right = field[row + w]
        field[row] = mode === 1 ? -left : left
        field[row + w + 1] = mode === 1 ? -right : right
    }
    field[0] = 0.5 * (field[1] + field[s])
    field[w + 1] = 0.5 * (field[w] + field[w + 1 + s])
    field[bottom] = 0.5 * (field[bottom + 1] + field[h * s])
    field[bottom + w + 1] = 0.5 * (field[bottom + w] + field[h * s + w + 1])
}

/** Carry `source` along the velocity field into `target` by backtracing each cell. */
function advect(
    tank: FluidTank,
    mode: 0 | 1 | 2,
    target: Float32Array,
    source: Float32Array,
    velU: Float32Array,
    velV: Float32Array,
    dt: number,
): void {
    const w = tank.width
    const h = tank.height
    const s = tank.stride
    const maxX = w + 0.5
    const maxY = h + 0.5
    for (let j = 1; j <= h; j++) {
        for (let i = 1; i <= w; i++) {
            const k = i + j * s
            let x = i - dt * velU[k]
            let y = j - dt * velV[k]
            if (x < 0.5) x = 0.5
            else if (x > maxX) x = maxX
            if (y < 0.5) y = 0.5
            else if (y > maxY) y = maxY
            const i0 = Math.floor(x)
            const j0 = Math.floor(y)
            const sx = x - i0
            const sy = y - j0
            const k0 = i0 + j0 * s
            target[k] =
                (1 - sx) * ((1 - sy) * source[k0] + sy * source[k0 + s]) +
                sx * ((1 - sy) * source[k0 + 1] + sy * source[k0 + 1 + s])
        }
    }
    setWalls(tank, mode, target)
}

/**
 * Remove the compressive part of the velocity field: solve for the pressure
 * whose gradient carries all of the divergence, then subtract it. The solve
 * starts from zero every time, because it finds the correction for whatever
 * divergence the field holds now; seeding it with the last solve would
 * subtract that old gradient a second time.
 */
export function project(tank: FluidTank, iterations: number): void {
    const { divergence, pressure, u, v } = tank
    const w = tank.width
    const h = tank.height
    const s = tank.stride
    for (let j = 1; j <= h; j++) {
        for (let i = 1; i <= w; i++) {
            const k = i + j * s
            divergence[k] = -0.5 * (u[k + 1] - u[k - 1] + v[k + s] - v[k - s])
        }
    }
    // Each cell averages only its interior neighbors, which writes the
    // no-flux wall condition into the stencil itself. Mirroring edge cells
    // into the wall ring once per sweep converges to the same answer, but it
    // feeds every edge cell a value one sweep stale, and on this budget of
    // sweeps that leaves noticeably more divergence behind.
    pressure.fill(0)
    const { neighborWeight } = tank
    for (let sweep = 0; sweep < iterations; sweep++) {
        for (let j = 1; j <= h; j++) {
            for (let i = 1; i <= w; i++) {
                const k = i + j * s
                const relaxed =
                    (divergence[k] + pressure[k - 1] + pressure[k + 1] + pressure[k - s] + pressure[k + s]) *
                    neighborWeight[k]
                pressure[k] += SOR_OMEGA * (relaxed - pressure[k])
            }
        }
    }

    // Mirror the edge pressure into the wall ring so the gradient at an edge
    // cell sees no pressure jump across the wall.
    setWalls(tank, 0, pressure)
    for (let j = 1; j <= h; j++) {
        for (let i = 1; i <= w; i++) {
            const k = i + j * s
            u[k] -= 0.5 * (pressure[k + 1] - pressure[k - 1])
            v[k] -= 0.5 * (pressure[k + s] - pressure[k - s])
        }
    }
    setWalls(tank, 1, u)
    setWalls(tank, 2, v)
}

/**
 * Push velocity along each curl's own spin, toward the core of the vortex
 * it belongs to. A 64-cell grid diffuses small eddies away within a few
 * frames; this puts back what the coarse grid loses so stirred smoke keeps
 * curling.
 */
function confineVorticity(tank: FluidTank, strength: number, dt: number): void {
    const { curl, u, v } = tank
    const w = tank.width
    const h = tank.height
    const s = tank.stride
    for (let j = 1; j <= h; j++) {
        for (let i = 1; i <= w; i++) {
            const k = i + j * s
            curl[k] = 0.5 * (v[k + 1] - v[k - 1] - (u[k + s] - u[k - s]))
        }
    }
    setWalls(tank, 0, curl)
    const scale = strength * dt
    for (let j = 1; j <= h; j++) {
        for (let i = 1; i <= w; i++) {
            const k = i + j * s
            const gx = 0.5 * (Math.abs(curl[k + 1]) - Math.abs(curl[k - 1]))
            const gy = 0.5 * (Math.abs(curl[k + s]) - Math.abs(curl[k - s]))
            const length = Math.sqrt(gx * gx + gy * gy) + 1e-6
            const spin = (curl[k] * scale) / length
            u[k] += gy * spin
            v[k] -= gx * spin
        }
    }
    setWalls(tank, 1, u)
    setWalls(tank, 2, v)
}

function interiorSum(tank: FluidTank, field: Float32Array): number {
    const s = tank.stride
    let sum = 0
    for (let j = 1; j <= tank.height; j++) {
        for (let i = 1; i <= tank.width; i++) sum += field[i + j * s]
    }
    return sum
}

/**
 * Advance the tank by `dt` seconds. Callers keep `dt` small and fixed; the
 * scheme is unconditionally stable, but confinement and injection are tuned
 * for steps near a 60 Hz frame.
 */
export function stepFluid(tank: FluidTank, dt: number, settings: FlowSettings): void {
    const { dye, hueX, hueY, prevDye, prevHueX, prevHueY, prevU, prevV, u, v } = tank

    if (settings.vorticity > 0) confineVorticity(tank, settings.vorticity, dt)
    if (settings.drag > 0) {
        const damping = Math.exp(-settings.drag * dt)
        for (let k = 0; k < u.length; k++) {
            u[k] *= damping
            v[k] *= damping
        }
    }

    // Project before self-advection too: advecting with a compressive field
    // smears momentum into the walls.
    project(tank, settings.iterations)
    prevU.set(u)
    prevV.set(v)
    advect(tank, 1, u, prevU, prevU, prevV, dt)
    advect(tank, 2, v, prevV, prevU, prevV, dt)
    project(tank, settings.iterations)

    // Backtraced bilinear advection gains or loses a little mass wherever
    // the discrete flow converges; rescale every dye field by one factor so
    // transport alone conserves the total exactly without shifting any hue.
    const before = interiorSum(tank, dye)
    prevDye.set(dye)
    prevHueX.set(hueX)
    prevHueY.set(hueY)
    advect(tank, 0, dye, prevDye, u, v, dt)
    advect(tank, 0, hueX, prevHueX, u, v, dt)
    advect(tank, 0, hueY, prevHueY, u, v, dt)
    if (before > CLEAR_DYE) {
        const after = interiorSum(tank, dye)
        if (after > CLEAR_DYE) {
            const correction = Math.min(1.25, Math.max(0.8, before / after))
            for (let k = 0; k < dye.length; k++) {
                dye[k] *= correction
                hueX[k] *= correction
                hueY[k] *= correction
            }
        }
    }

    if (settings.fade > 0 || settings.fadeFloor > 0) {
        const keep = Math.exp(-settings.fade * dt)
        const floor = settings.fadeFloor * dt
        for (let k = 0; k < dye.length; k++) {
            const density = dye[k]
            if (density <= 0) continue
            const faded = density * keep - floor
            if (faded <= CLEAR_DYE) {
                dye[k] = 0
                hueX[k] = 0
                hueY[k] = 0
            } else {
                const ratio = faded / density
                dye[k] = faded
                hueX[k] *= ratio
                hueY[k] *= ratio
            }
        }
    }
}

/** Bounds of the cells a splat at (x, y) touches, clamped to the interior. */
function splatWindow(tank: FluidTank, x: number, y: number, radius: number, out: Int32Array): void {
    const reach = Math.ceil(radius * 2.2)
    out[0] = Math.max(1, Math.floor(x) - reach)
    out[1] = Math.min(tank.width, Math.ceil(x) + reach)
    out[2] = Math.max(1, Math.floor(y) - reach)
    out[3] = Math.min(tank.height, Math.ceil(y) + reach)
}

const splatBounds = new Int32Array(4)

/**
 * Pull the velocity near (x, y) toward (vx, vy), weighted by a Gaussian of
 * `radius` cells. Blending toward a target instead of adding a force keeps a
 * held finger from pumping unbounded energy into the tank.
 */
export function stirVelocity(
    tank: FluidTank,
    x: number,
    y: number,
    radius: number,
    vx: number,
    vy: number,
    rate: number,
): void {
    const r = Math.min(MAX_SPLAT_RADIUS, Math.max(0.5, radius))
    const blend = Math.min(1, Math.max(0, rate))
    if (blend <= 0) return
    splatWindow(tank, x, y, r, splatBounds)
    const { u, v } = tank
    const s = tank.stride
    const inverse = 1 / (r * r)
    for (let j = splatBounds[2]; j <= splatBounds[3]; j++) {
        const dy = j - y
        for (let i = splatBounds[0]; i <= splatBounds[1]; i++) {
            const dx = i - x
            const weight = blend * Math.exp(-(dx * dx + dy * dy) * inverse)
            if (weight < 1e-4) continue
            const k = i + j * s
            u[k] += weight * (vx - u[k])
            v[k] += weight * (vy - v[k])
        }
    }
}

/**
 * Paint dye of hue angle `hue` (radians) near (x, y). Density rises toward
 * `density` and the cell's hue swings toward `hue`, both at up to `rate` per
 * call under a Gaussian of `radius` cells. Injection never thins dye that is
 * already denser than this brush, so a light touch can recolor a thick plume
 * without punching a hole in it.
 */
export function injectDye(
    tank: FluidTank,
    x: number,
    y: number,
    radius: number,
    density: number,
    hue: number,
    rate: number,
): void {
    const r = Math.min(MAX_SPLAT_RADIUS, Math.max(0.5, radius))
    const blend = Math.min(1, Math.max(0, rate))
    if (blend <= 0 || density <= 0) return
    const tx = Math.cos(hue)
    const ty = Math.sin(hue)
    splatWindow(tank, x, y, r, splatBounds)
    const { dye, hueX, hueY } = tank
    const s = tank.stride
    const inverse = 1 / (r * r)
    for (let j = splatBounds[2]; j <= splatBounds[3]; j++) {
        const dy = j - y
        for (let i = splatBounds[0]; i <= splatBounds[1]; i++) {
            const dx = i - x
            const weight = blend * Math.exp(-(dx * dx + dy * dy) * inverse)
            if (weight < 1e-4) continue
            const k = i + j * s
            const current = dye[k]
            const clear = current <= CLEAR_DYE
            const mx = clear ? tx : hueX[k] / current
            const my = clear ? ty : hueY[k] / current
            const next = current < density ? current + weight * (density - current) : current
            dye[k] = next
            hueX[k] = next * (mx + weight * (tx - mx))
            hueY[k] = next * (my + weight * (ty - my))
        }
    }
}

/**
 * Shade the dye into RGBA bytes, one pixel per interior cell, row-major.
 *
 * Color comes from `wheel`, packed RGB triples in [0, 1] for evenly spaced
 * hue angles around a full turn starting at 0, looked up by the direction of
 * each cell's mean hue vector. Intensity rides in alpha, so a thinning plume
 * fades to the same hue instead of through grey. A clear cell is written as
 * fully transparent black, so clear water adds nothing to the canvas.
 * Returns how many cells came out visible, so a clear tank can skip the
 * upload entirely.
 */
export function shadeDye(tank: FluidTank, wheel: Float32Array, out: Uint8ClampedArray, gain: number): number {
    const { dye, hueX, hueY } = tank
    const w = tank.width
    const s = tank.stride
    const bins = Math.floor(wheel.length / 3)
    let lit = 0
    let o = 0
    for (let j = 1; j <= tank.height; j++) {
        for (let i = 1; i <= w; i++) {
            const k = i + j * s
            const density = dye[k]
            const hx = hueX[k]
            const hy = hueY[k]
            const length = Math.sqrt(hx * hx + hy * hy)
            let alpha = 0
            // Dyes that cancel exactly have no hue left to show, so they
            // stay clear rather than defaulting to red.
            if (density > CLEAR_DYE && length > 0) {
                const coherence = Math.min(1, length / (density * SEAM_COHERENCE))
                const seam = SEAM_FLOOR + (1 - SEAM_FLOOR) * coherence * coherence * (3 - 2 * coherence)
                alpha = Math.min(1, (1 - Math.exp(-density * DENSITY_KNEE)) ** 0.8 * gain * seam)
            }
            if (alpha * 255 < 0.5) {
                out[o] = 0
                out[o + 1] = 0
                out[o + 2] = 0
                out[o + 3] = 0
            } else {
                let turn = Math.atan2(hy, hx) / TURN
                if (turn < 0) turn += 1
                const entry = (Math.round(turn * bins) % bins) * 3
                out[o] = wheel[entry] * 255
                out[o + 1] = wheel[entry + 1] * 255
                out[o + 2] = wheel[entry + 2] * 255
                out[o + 3] = alpha * 255
                lit++
            }
            o += 4
        }
    }
    return lit
}

/**
 * True when no dye is left anywhere and no current is faster than `speed`
 * cells per second, so no step could change what the tank shows.
 */
export function isAtRest(tank: FluidTank, speed: number): boolean {
    const { dye, u, v } = tank
    const limit = speed * speed
    for (let k = 0; k < dye.length; k++) {
        if (dye[k] > 0 || u[k] * u[k] + v[k] * v[k] > limit) return false
    }
    return true
}

/** Stop every current, leaving any dye where it is. */
export function stillWater(tank: FluidTank): void {
    tank.u.fill(0)
    tank.v.fill(0)
}

/** Total dye density across the interior. */
export function totalDye(tank: FluidTank): number {
    return interiorSum(tank, tank.dye)
}

/** Sum of squared interior velocities, a proxy for the flow's kinetic energy. */
export function kineticEnergy(tank: FluidTank): number {
    const { u, v } = tank
    const s = tank.stride
    let energy = 0
    for (let j = 1; j <= tank.height; j++) {
        for (let i = 1; i <= tank.width; i++) {
            const k = i + j * s
            energy += u[k] * u[k] + v[k] * v[k]
        }
    }
    return energy
}

/** Root-mean-square divergence over the interior, by central differences. */
export function divergenceRms(tank: FluidTank): number {
    const { u, v } = tank
    const s = tank.stride
    let sum = 0
    for (let j = 1; j <= tank.height; j++) {
        for (let i = 1; i <= tank.width; i++) {
            const k = i + j * s
            const div = 0.5 * (u[k + 1] - u[k - 1] + v[k + s] - v[k - s])
            sum += div * div
        }
    }
    return Math.sqrt(sum / (tank.width * tank.height))
}
