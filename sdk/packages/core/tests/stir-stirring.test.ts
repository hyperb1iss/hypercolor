import { describe, expect, test } from 'bun:test'

import type {
    DeviceButtonInputState,
    InputData,
    KeyboardInputState,
    KeyInputEvent,
    MouseInputState,
    TouchContact,
    TouchInputEvent,
    TouchInputState,
} from 'hypercolor'

import type { Contacts } from '../../../src/effects/_shared/contacts'
import { createContacts, keyPoint } from '../../../src/effects/_shared/contacts'
import { totalDye } from '../../../src/effects/stir/fluid'
import type { Stirring, StirSettings } from '../../../src/effects/stir/stirring'
import { createStirring } from '../../../src/effects/stir/stirring'

const W = 640
const H = 480
const FPS = 60
/**
 * These tests step the sim for tens of simulated seconds; a loaded machine can
 * stretch that past the default timeout without anything being wrong.
 */
const SIM_TIMEOUT_MS = 60_000

const PALETTES = ['SilkCircuit', 'Aurora', 'Cyberpunk', 'Vaporwave', 'Ocean', 'Ice', 'Fire', 'Sunset']

function defaults(overrides: Partial<StirSettings> = {}): StirSettings {
    return {
        ambience: 12 / 60,
        bloom: 0.5,
        brightness: 0.8,
        linger: 0.5,
        palette: 'SilkCircuit',
        strength: 0.6,
        swirl: 0.55,
        ...overrides,
    }
}

let seq = 0

function contact(device: string, id: number, nx: number, ny: number, pressure = 0.7): TouchContact {
    return {
        canvas: { nx, ny, x: nx * (W - 1) + 0.5, y: ny * (H - 1) + 0.5 },
        contact: id,
        device,
        pressure,
        x: nx,
        y: ny,
    }
}

function edge(phase: TouchInputEvent['phase'], held: TouchContact): TouchInputEvent {
    return { ...held, atMs: 0, kind: 'touch', phase, repeatCount: 1, seq: ++seq, source: 'test' }
}

function touchState(touches: TouchContact[] = [], events: TouchInputEvent[] = []): TouchInputState {
    return { down: touches.length > 0, events, touches }
}

function press(): DeviceButtonInputState {
    return {
        buttons: {},
        events: [
            {
                atMs: 0,
                button: 'mode',
                device: 'pad',
                kind: 'device_button',
                repeatCount: 1,
                seq: ++seq,
                source: 'test',
                state: 'pressed',
            },
        ],
        held: [],
    }
}

function keyEvent(key: string, state: KeyInputEvent['state']): KeyInputEvent {
    return { atMs: 0, key, kind: 'key', repeatCount: 1, seq: ++seq, source: 'kbd0', state }
}

function keyboard(events: KeyInputEvent[], down: string[] = []): KeyboardInputState {
    return { events, keys: Object.fromEntries(down.map((key) => [key, true])), recent: [] }
}

/** A mouse over the canvas at (nx, ny), with the left button held when `down`. */
function mouse(nx: number, ny: number, down: boolean, state?: 'pressed' | 'released'): MouseInputState {
    return {
        available: true,
        buttons: down ? { left: true } : {},
        down,
        events: state
            ? [{ atMs: 0, button: 'left', kind: 'button', repeatCount: 1, seq: ++seq, source: 'mouse0', state }]
            : [],
        mode: 'absolute',
        nx,
        ny,
        scroll: { line120X: 0, line120Y: 0, pixelX: 0, pixelY: 0 },
        velocity: 0,
        x: nx * W,
        y: ny * H,
    }
}

interface Frame {
    touch?: TouchInputState
    buttons?: DeviceButtonInputState
    keyboard?: KeyboardInputState
    mouse?: MouseInputState
}

function inputData(frame: Frame): InputData {
    return {
        declared: true,
        degraded: false,
        deviceButtons: frame.buttons ?? { buttons: {}, events: [], held: [] },
        dropped: 0,
        fresh: true,
        healthy: true,
        keyboard: frame.keyboard ?? { events: [], keys: {}, recent: [] },
        mouse: frame.mouse ?? { ...mouse(0, 0, false), available: false, mode: 'none' },
        routed: true,
        touch: frame.touch ?? touchState(),
    }
}

/** A stirring instrument fed through the shared contact tracker, the way the effect page feeds it. */
interface Rig {
    stirring: Stirring
    contacts: Contacts
}

function rig(width = W, height = H): Rig {
    const stirring = createStirring()
    stirring.fit(width, height)
    return { contacts: createContacts(), stirring }
}

function step(r: Rig, time: number, settings: StirSettings, frame: Frame = {}): void {
    r.stirring.advance(time, r.contacts.read(inputData(frame), time, W, H), settings)
}

/** Advance `seconds` of frames with nothing pressed, starting at `from`. */
function idle(r: Rig, from: number, seconds: number, settings: StirSettings): number {
    let time = from
    for (let f = 0; f < seconds * FPS; f++) {
        time += 1 / FPS
        step(r, time, settings)
    }
    return time
}

/** Land and lift a contact inside one frame, the way a quick pad tap reports. */
function tap(r: Rig, time: number, settings: StirSettings, nx: number, ny: number, id = 1): void {
    const held = contact('push2', id, nx, ny, 0.8)
    step(r, time, settings, { touch: touchState([], [edge('began', held), edge('ended', held)]) })
}

function hueAt(stirring: Stirring, nx: number, ny: number, width = W, height = H): number | null {
    const tank = stirring.fit(width, height)
    const out = new Uint8ClampedArray(tank.width * tank.height * 4)
    stirring.shade(out)
    const i = Math.min(tank.width - 1, Math.floor(nx * tank.width))
    const j = Math.min(tank.height - 1, Math.floor(ny * tank.height))
    const o = (j * tank.width + i) * 4
    const [r, g, b, a] = out.subarray(o, o + 4)
    if (a === 0) return null
    const max = Math.max(r, g, b)
    const span = max - Math.min(r, g, b)
    if (span === 0) return null
    const sector = max === r ? (g - b) / span : max === g ? 2 + (b - r) / span : 4 + (r - g) / span
    return (((sector * 60) % 360) + 360) % 360
}

function hueGap(a: number, b: number): number {
    const gap = Math.abs(a - b) % 360
    return gap > 180 ? 360 - gap : gap
}

function shadeAll(stirring: Stirring): { lit: number; out: Uint8ClampedArray } {
    const tank = stirring.fit(W, H)
    const out = new Uint8ClampedArray(tank.width * tank.height * 4).fill(9)
    const lit = stirring.shade(out)
    return { lit, out }
}

describe('stir overlay', () => {
    test(
        'an untouched tank with Ambience at 0 paints nothing at all',
        () => {
            const r = rig()
            const settings = defaults({ ambience: 0 })
            idle(r, 1, 5, settings)
            expect(r.stirring.ambience.alpha).toBe(0)
            expect(r.stirring.resting).toBe(true)
            const { lit, out } = shadeAll(r.stirring)
            expect(lit).toBe(0)
            expect(out.every((byte) => byte === 0)).toBe(true)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'a quick tap blooms, then the tank clears to nothing and comes to rest',
        () => {
            const r = rig()
            const settings = defaults({ ambience: 0 })
            let time = idle(r, 1, 0.1, settings)
            time += 1 / FPS
            tap(r, time, settings, 0.5, 0.9)
            time = idle(r, time, 0.5, settings)
            expect(shadeAll(r.stirring).lit).toBeGreaterThan(0)

            idle(r, time, 30, settings)
            expect(r.stirring.resting).toBe(true)
            const { lit, out } = shadeAll(r.stirring)
            expect(lit).toBe(0)
            expect(out.every((byte) => byte === 0)).toBe(true)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'ambience breathes in the base dye only while it is turned up',
        () => {
            const r = rig()
            let peak = 0
            let time = 1
            for (let f = 0; f < FPS * 4; f++) {
                time += 1 / FPS
                step(r, time, defaults())
                peak = Math.max(peak, r.stirring.ambience.alpha)
            }
            expect(peak).toBeGreaterThan(0.02)
            expect(peak).toBeLessThan(0.2)
        },
        SIM_TIMEOUT_MS,
    )
})

describe('stir input', () => {
    test(
        'replayed edges on a second draw in the same frame never puff twice',
        () => {
            const once = rig()
            const twice = rig()
            const settings = defaults()
            idle(once, 1, 0.1, settings)
            const start = idle(twice, 1, 0.1, settings)

            const held = contact('push2', 3, 0.4, 0.8)
            const events = [edge('began', held), edge('ended', held)]
            const time = start + 1 / FPS
            step(once, time, settings, { touch: touchState([], events) })
            step(twice, time, settings, { touch: touchState([], events) })
            step(twice, time, settings, { touch: touchState([], events) })
            idle(once, time, 0.2, settings)
            idle(twice, time, 0.2, settings)
            expect(totalDye(twice.stirring.fit(W, H))).toBeCloseTo(totalDye(once.stirring.fit(W, H)), 6)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'contacts with no canvas point are skipped and a cancelled hold stops stirring',
        () => {
            const r = rig()
            const settings = defaults({ ambience: 0 })
            const unplaced = { ...contact('far', 1, 0.5, 0.5), canvas: null }
            let time = 1
            for (let f = 0; f < 30; f++) {
                time += 1 / FPS
                const events = f === 0 ? [edge('began', unplaced)] : []
                step(r, time, settings, { touch: touchState([unplaced], events) })
            }
            expect(r.stirring.activeContacts).toBe(0)
            expect(shadeAll(r.stirring).lit).toBe(0)

            const held = contact('pad', 2, 0.3, 0.3)
            time += 1 / FPS
            step(r, time, settings, { touch: touchState([held], [edge('began', held)]) })
            expect(r.stirring.activeContacts).toBe(1)
            time += 1 / FPS
            step(r, time, settings, { touch: touchState([], [edge('cancelled', held)]) })
            expect(r.stirring.activeContacts).toBe(0)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'caps the contacts that stir at ten however many land',
        () => {
            const r = rig()
            const settings = defaults()
            const many: TouchContact[] = []
            for (let i = 0; i < 50; i++)
                many.push(contact('pad', i, (i % 10) / 10 + 0.05, Math.floor(i / 10) / 5 + 0.1))
            let time = 1
            for (let f = 0; f < 10; f++) {
                time += 1 / FPS
                const events = f === 0 ? many.map((held) => edge('began', held)) : []
                step(r, time, settings, { touch: touchState(many, events) })
            }
            expect(r.stirring.activeContacts).toBe(10)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'a fast run of touches paints two dyes and the run after a pause moves on',
        () => {
            const r = rig()
            const settings = defaults({ bloom: 0, palette: 'SilkCircuit', swirl: 0 })
            let time = idle(r, 1, 0.1, settings)
            const spots = [0.1, 0.26, 0.42, 0.58, 0.74, 0.9]
            for (const [n, nx] of spots.entries()) {
                time += 1 / FPS
                tap(r, time, settings, nx, 0.3, n)
            }
            time = idle(r, time, 0.05, settings)
            const run = spots.map((nx) => hueAt(r.stirring, nx, 0.3))
            expect(run.every((hue) => hue !== null)).toBe(true)
            const distinct: number[] = []
            for (const hue of run as number[]) {
                if (!distinct.some((seen) => hueGap(seen, hue) < 8)) distinct.push(hue)
            }
            expect(distinct).toHaveLength(2)

            // A pause ends the run, and the next press opens a pair with a new dye in it.
            time = idle(r, time, 0.5, settings)
            time += 1 / FPS
            tap(r, time, settings, 0.2, 0.8, 20)
            time += 1 / FPS
            tap(r, time, settings, 0.8, 0.8, 21)
            time = idle(r, time, 0.05, settings)
            const next = [hueAt(r.stirring, 0.2, 0.8), hueAt(r.stirring, 0.8, 0.8)] as number[]
            expect(next.some((hue) => distinct.every((seen) => hueGap(seen, hue) >= 8))).toBe(true)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'runs split by a pause never share a dye across the gap, in every palette',
        () => {
            for (const palette of PALETTES) {
                const r = rig()
                const settings = defaults({ bloom: 0, palette, swirl: 0 })
                let time = idle(r, 1, 0.1, settings)
                const runs: number[][] = []
                for (let n = 0; n < 4; n++) {
                    const y = 0.14 + n * 0.24
                    time += 1 / FPS
                    tap(r, time, settings, 0.2, y, n * 2)
                    time += 1 / FPS
                    tap(r, time, settings, 0.8, y, n * 2 + 1)
                    time = idle(r, time, 0.05, settings)
                    const hues = [hueAt(r.stirring, 0.2, y), hueAt(r.stirring, 0.8, y)]
                    expect(hues.every((hue) => hue !== null)).toBe(true)
                    runs.push(hues as number[])
                    time = idle(r, time, 0.5, settings)
                }
                for (let n = 1; n < runs.length; n++) {
                    // The press that opens a run differs from the one that closed the last.
                    expect(hueGap(runs[n - 1][1], runs[n][0])).toBeGreaterThan(8)
                    // A palette with three dyes or more never paints the same pair twice running.
                    if (palette === 'SilkCircuit' || palette === 'Aurora' || palette === 'Sunset') {
                        const fresh = runs[n].some((hue) => runs[n - 1].every((seen) => hueGap(seen, hue) > 8))
                        expect(fresh).toBe(true)
                    }
                }
            }
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'a press that waited for a free slot stirs in the dye it landed in',
        () => {
            const r = rig()
            const settings = defaults({ palette: 'SilkCircuit', swirl: 0 })
            let time = idle(r, 1, 0.1, settings)
            const ten: TouchContact[] = []
            for (let i = 0; i < 10; i++) ten.push(contact('pad', i, 0.08 + (i % 5) * 0.1, i < 5 ? 0.1 : 0.25))
            time += 1 / FPS
            step(r, time, settings, {
                touch: touchState(
                    ten,
                    ten.map((held) => edge('began', held)),
                ),
            })
            const late = contact('pad', 99, 0.85, 0.8)
            time += 1 / FPS
            step(r, time, settings, { touch: touchState([...ten, late], [edge('began', late)]) })
            for (let f = 0; f < 6; f++) {
                time += 1 / FPS
                step(r, time, settings, { touch: touchState([...ten, late]) })
            }
            const landed = hueAt(r.stirring, 0.85, 0.8)
            expect(landed).not.toBeNull()

            // One of the ten lets go, and the late press takes its slot.
            const rest = ten.slice(1)
            time += 1 / FPS
            step(r, time, settings, { touch: touchState([...rest, late], [edge('ended', ten[0])]) })
            for (let f = 0; f < FPS * 1.5; f++) {
                time += 1 / FPS
                step(r, time, settings, { touch: touchState([...rest, late]) })
            }
            expect(r.stirring.activeContacts).toBe(10)
            const stirred = hueAt(r.stirring, 0.85, 0.8)
            expect(stirred).not.toBeNull()
            if (landed !== null && stirred !== null) expect(hueGap(landed, stirred)).toBeLessThan(10)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'two touches in a row never share a dye, in every palette',
        () => {
            for (const palette of PALETTES) {
                const r = rig()
                const settings = defaults({ bloom: 0, palette, swirl: 0 })
                let time = idle(r, 1, 0.1, settings)
                for (let n = 0; n < 4; n++) {
                    time += 1 / FPS
                    tap(r, time, settings, 0.15 + n * 0.23, 0.5, n)
                }
                time = idle(r, time, 0.1, settings)
                const hues = [0, 1, 2, 3].map((n) => hueAt(r.stirring, 0.15 + n * 0.23, 0.5))
                for (let n = 1; n < hues.length; n++) {
                    const previous = hues[n - 1]
                    const current = hues[n]
                    expect(previous).not.toBeNull()
                    expect(current).not.toBeNull()
                    if (previous !== null && current !== null) expect(hueGap(previous, current)).toBeGreaterThan(8)
                }
            }
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'a device button steps the base dye that the ambience breathes and the next touch paints',
        () => {
            const r = rig()
            const settings = defaults({ bloom: 0, swirl: 0 })
            let time = 1.1
            step(r, time, settings)
            const before = [r.stirring.ambience.r, r.stirring.ambience.g, r.stirring.ambience.b]

            time += 1 / FPS
            step(r, time, settings, { buttons: press() })
            const after = [r.stirring.ambience.r, r.stirring.ambience.g, r.stirring.ambience.b]
            expect(after).not.toEqual(before)

            time += 1 / FPS
            tap(r, time, settings, 0.5, 0.5)
            idle(r, time, 0.1, settings)
            const painted = hueAt(r.stirring, 0.5, 0.5)
            const [red, green, blue] = after
            const max = Math.max(red, green, blue)
            const span = max - Math.min(red, green, blue)
            const sector =
                max === red ? (green - blue) / span : max === green ? 2 + (blue - red) / span : 4 + (red - green) / span
            expect(painted).not.toBeNull()
            if (painted !== null) expect(hueGap(painted, (((sector * 60) % 360) + 360) % 360)).toBeLessThan(6)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'a held contact keeps its dye when the canvas changes aspect',
        () => {
            const r = rig()
            const settings = defaults({ bloom: 0, swirl: 0 })
            const held = contact('pad', 1, 0.5, 0.5)
            let time = 1
            for (let f = 0; f < 20; f++) {
                time += 1 / FPS
                step(r, time, settings, { touch: touchState([held], f === 0 ? [edge('began', held)] : []) })
            }
            const before = hueAt(r.stirring, 0.5, 0.5)

            r.stirring.fit(1920, 1080)
            for (let f = 0; f < 20; f++) {
                time += 1 / FPS
                step(r, time, settings, { touch: touchState([held]) })
            }
            expect(r.stirring.activeContacts).toBe(1)
            expect(before).not.toBeNull()
            const after = hueAt(r.stirring, 0.5, 0.5, 1920, 1080)
            expect(after).not.toBeNull()
            if (before !== null && after !== null) expect(hueGap(before, after)).toBeLessThan(3)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'a press that never moves keeps blooming outward',
        () => {
            const r = rig()
            const settings = defaults({ ambience: 0 })
            const held = contact('push2', 9, 0.3, 0.75)
            let time = 1
            const lit: number[] = []
            for (let f = 0; f <= FPS * 3; f++) {
                time += 1 / FPS
                step(r, time, settings, { touch: touchState([held], f === 0 ? [edge('began', held)] : []) })
                if (f === FPS / 2 || f === FPS * 3) lit.push(shadeAll(r.stirring).lit)
            }
            expect(lit[1]).toBeGreaterThan(lit[0] * 1.5)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'a key press puffs dye where the key sits and stirs until it is released',
        () => {
            const r = rig()
            const settings = defaults({ ambience: 0, bloom: 0, swirl: 0 })
            let time = idle(r, 1, 0.1, settings)
            time += 1 / FPS
            step(r, time, settings, { keyboard: keyboard([keyEvent('g', 'pressed')], ['g']) })
            expect(r.stirring.activeContacts).toBe(1)
            for (let f = 0; f < 6; f++) {
                time += 1 / FPS
                step(r, time, settings, { keyboard: keyboard([], ['g']) })
            }
            const { nx, ny } = keyPoint('g')
            expect(hueAt(r.stirring, nx, ny)).not.toBeNull()

            time += 1 / FPS
            step(r, time, settings, { keyboard: keyboard([keyEvent('g', 'released')]) })
            expect(r.stirring.activeContacts).toBe(0)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'a held mouse button dragged across the tank pushes the water along its motion',
        () => {
            const r = rig()
            const tank = r.stirring.fit(W, H)
            const settings = defaults({ ambience: 0, bloom: 0, swirl: 0 })
            let time = idle(r, 1, 0.1, settings)
            const frames = FPS / 2
            for (let f = 0; f <= frames; f++) {
                time += 1 / FPS
                const nx = 0.25 + (0.5 * f) / frames
                step(r, time, settings, { mouse: mouse(nx, 0.5, true, f === 0 ? 'pressed' : undefined) })
            }
            expect(r.stirring.activeContacts).toBe(1)
            // A closed tank carries no net flow through any column, so the
            // push shows on the drag's own path, with the return flow around it.
            const row = Math.round(0.5 + 0.5 * tank.height)
            let along = 0
            let across = 0
            for (let j = row - 1; j <= row + 1; j++) {
                for (let i = Math.round(tank.width * 0.4); i <= Math.round(tank.width * 0.7); i++) {
                    along += tank.u[i + j * tank.stride]
                    across += Math.abs(tank.v[i + j * tank.stride])
                }
            }
            expect(along).toBeGreaterThan(0)
            expect(along).toBeGreaterThan(across)

            time += 1 / FPS
            step(r, time, settings, { mouse: mouse(0.75, 0.5, false, 'released') })
            expect(r.stirring.activeContacts).toBe(0)
        },
        SIM_TIMEOUT_MS,
    )

    test(
        'a key that lifts and lands again inside one frame stirs on in its second dye',
        () => {
            // The same two presses, once spread over three frames and once
            // packed into one, then held.
            const spread = rig()
            const packed = rig()
            const settings = defaults({ ambience: 0, bloom: 0, swirl: 0 })
            let time = idle(spread, 1, 0.1, settings)
            idle(packed, 1, 0.1, settings)
            time += 1 / FPS
            step(spread, time, settings, { keyboard: keyboard([keyEvent('h', 'pressed')], ['h']) })
            step(packed, time, settings, {
                keyboard: keyboard(
                    [keyEvent('h', 'pressed'), keyEvent('h', 'released'), keyEvent('h', 'pressed')],
                    ['h'],
                ),
            })
            expect(packed.stirring.activeContacts).toBe(1)
            time += 1 / FPS
            step(spread, time, settings, { keyboard: keyboard([keyEvent('h', 'released')]) })
            step(packed, time, settings, { keyboard: keyboard([], ['h']) })
            time += 1 / FPS
            step(spread, time, settings, { keyboard: keyboard([keyEvent('h', 'pressed')], ['h']) })
            step(packed, time, settings, { keyboard: keyboard([], ['h']) })
            for (let f = 0; f < 30; f++) {
                time += 1 / FPS
                step(spread, time, settings, { keyboard: keyboard([], ['h']) })
                step(packed, time, settings, { keyboard: keyboard([], ['h']) })
            }
            expect(packed.stirring.activeContacts).toBe(1)
            const { nx, ny } = keyPoint('h')
            const expected = hueAt(spread.stirring, nx, ny)
            const actual = hueAt(packed.stirring, nx, ny)
            expect(expected).not.toBeNull()
            expect(actual).not.toBeNull()
            if (expected !== null && actual !== null) expect(hueGap(expected, actual)).toBeLessThan(10)
        },
        SIM_TIMEOUT_MS,
    )
})

describe('stir flow', () => {
    for (const swirl of [0, 0.55, 1]) {
        test(
            `currents come to rest after a stir at Swirl ${Math.round(swirl * 100)}`,
            () => {
                const r = rig()
                const tank = r.stirring.fit(W, H)
                const settings = defaults({ ambience: 0, swirl })
                let time = 1
                for (let f = 0; f < FPS * 2; f++) {
                    time += 1 / FPS
                    const angle = (f / FPS) * 4
                    const held = contact('pad', 1, 0.5 + 0.25 * Math.cos(angle), 0.5 + 0.25 * Math.sin(angle))
                    step(r, time, settings, { touch: touchState([held], f === 0 ? [edge('began', held)] : []) })
                }
                expect(r.stirring.resting).toBe(false)

                idle(r, time, 60, settings)
                expect(r.stirring.resting).toBe(true)
                let fastest = 0
                for (let k = 0; k < tank.u.length; k++) fastest = Math.max(fastest, Math.hypot(tank.u[k], tank.v[k]))
                expect(fastest).toBe(0)
            },
            SIM_TIMEOUT_MS,
        )
    }

    test(
        'survives a long stall and time running backwards',
        () => {
            const r = rig()
            const tank = r.stirring.fit(W, H)
            const settings = defaults({ bloom: 1, strength: 1, swirl: 1 })
            const held = contact('pad', 1, 0.5, 0.5)
            step(r, 1, settings, { touch: touchState([held], [edge('began', held)]) })
            step(r, 6, settings, { touch: touchState([contact('pad', 1, 0.9, 0.1)]) })
            step(r, 2, settings, { touch: touchState([contact('pad', 1, 0.1, 0.9)]) })
            idle(r, 2, 2, settings)
            let finite = true
            for (let k = 0; k < tank.u.length; k++) {
                if (!Number.isFinite(tank.u[k]) || !Number.isFinite(tank.v[k]) || !Number.isFinite(tank.dye[k]))
                    finite = false
            }
            expect(finite).toBe(true)
        },
        SIM_TIMEOUT_MS,
    )
})
