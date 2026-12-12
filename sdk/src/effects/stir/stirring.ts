/**
 * Stir's instrument: turns presses (fingers, keys, and pointer clicks) and
 * device buttons into dye and currents in a fluid tank, keeps the tank's
 * clock, and shades it. Nothing here touches the DOM, so the whole
 * press-to-dye path runs headless; the effect page only fills its canvas
 * black, paints the ambience wash, and upscales the shaded tank.
 */

import type { ContactFrame } from '../_shared/contacts'
import { paletteTones } from '../_shared/tones'
import type { FlowSettings, FluidTank } from './fluid'
import { createFluidTank, injectDye, isAtRest, shadeDye, stepFluid, stillWater, stirVelocity } from './fluid'

/** Control values, normalized to [0, 1] apart from the palette name. */
export interface StirSettings {
    palette: string
    swirl: number
    /** [0.1, 1] */
    linger: number
    /** [0.1, 1] */
    strength: number
    bloom: number
    /** The Ambience control over its maximum of 60. */
    ambience: number
    /** [0.1, 1] */
    brightness: number
}

/** The breathing wash behind the dye, as 0-255 color; an alpha of 0 means paint nothing. */
export interface AmbienceWash {
    r: number
    g: number
    b: number
    alpha: number
}

export interface Stirring {
    /** Fit the tank to a canvas, reallocating only when the grid changes shape. */
    fit(width: number, height: number): FluidTank
    /** Take this frame's presses and advance the tank to `time`, in seconds. */
    advance(time: number, contacts: ContactFrame, settings: StirSettings): void
    /** Shade the tank into `out`, one RGBA pixel per cell; returns how many cells are visible. */
    shade(out: Uint8ClampedArray): number
    /** This frame's ambience wash. */
    readonly ambience: AmbienceWash
    /** Contacts currently stirring the tank. */
    readonly activeContacts: number
    /** True while the tank is clear and still, so frames skip the sim entirely. */
    readonly resting: boolean
}

/** A held press, feeding dye and motion into the tank every step. */
interface Stirrer {
    active: boolean
    /** The press's contact id. */
    id: string
    /** Position in tank cells. */
    x: number
    y: number
    /** Smoothed contact motion, cells per second. */
    vx: number
    vy: number
    pressure: number
    /** Hue angle of this contact's dye in radians, fixed for its whole hold. */
    hue: number
    /** Direction a still press blooms toward, in radians. */
    heading: number
    /** Seconds held. */
    age: number
    /** Frame that last saw this contact held. */
    seen: number
}

/** A one-shot plume thrown where a contact lands, even one that lifts before the next frame. */
interface Puff {
    x: number
    y: number
    pressure: number
    hue: number
    heading: number
}

/** A palette's stops as dyes: vivid colors at full brightness and their hue angles. */
interface PaletteDyes {
    count: number
    colors: Float32Array
    hues: Float32Array
}

/** Each new contact walks 1 - 1/phi of the way around the palette's dyes. */
const PALETTE_STEP = 0.381966
const GOLDEN_ANGLE = 2.399963
/** A pause this long between presses ends a run, and the next run takes the next pair of dyes. */
const PHRASE_GAP_S = 0.35
/** The longest a run keeps one pair, so nonstop playing still moves through the palette. */
const RUN_LENGTH = 16
/** Stops closer than this in hue, in radians, collapse into one dye. */
const DISTINCT_HUE = (12 / 180) * Math.PI

/**
 * Output ceiling for the densest dye. Dye mixes rather than adds, so
 * overlapping plumes cannot clip toward white, and the ceiling can sit
 * closer to full than Touch Ripple's additive one.
 */
const HEADROOM = 0.9

/** About 64x48 at 4:3, cheap enough to step several times a frame. */
const TARGET_CELLS = 64 * 48
const MAX_FRAME_S = 0.25
/** Longest single sim step; slower frames split into substeps up to the cap. */
const MAX_STEP_S = 1 / 30
const MAX_SUBSTEPS = 4
const PRESSURE_SWEEPS = 20
const MAX_STIRRERS = 10
const MAX_PUFFS = 12
const WHEEL_SIZE = 360
const TURN = Math.PI * 2

// Brush tuning in cells and seconds for a 64x48 tank. Radii and speeds scale
// with the grid's geometric mean, so wide and tall canvases behave alike.
const REFERENCE_CELLS = 64 * 48
const BRUSH_RADIUS = 2.2
/** Momentum spreads wider than dye, so a finger moves a swath of water around its plume. */
const PUSH_SPREAD = 1.5
const DYE_PEAK = 2.2
const DYE_RATE = 9
const FOLLOW_RATE = 14
const MAX_STIR_SPEED = 90
/** Contact speed, in cells per second, past which a press counts as a drag. */
const DRAG_SPEED = 4
const BLOOM_SPEED = 60
const BLOOM_RATE = 6
const PUFF_SPEED = 140
const MOTION_SMOOTHING_S = 0.05
const MAX_VORTICITY = 9
/** Linear fade that takes the last faint wisps to exactly clear. */
const FADE_FLOOR = 0.012
/** Currents slower than this, in cells per second, count as still water. */
const REST_SPEED = 0.05

/** Hue angle of an RGB color in radians, [0, 2pi). */
function hueAngle(r: number, g: number, b: number): number {
    const max = Math.max(r, g, b)
    const span = max - Math.min(r, g, b)
    if (span <= 1e-6) return 0
    let sector: number
    if (max === r) sector = (g - b) / span
    else if (max === g) sector = 2 + (b - r) / span
    else sector = 4 + (r - g) / span
    const turn = sector / 6
    return (turn < 0 ? turn + 1 : turn) * TURN
}

function hueGap(a: number, b: number): number {
    const gap = Math.abs(a - b) % TURN
    return gap > Math.PI ? TURN - gap : gap
}

/**
 * Turn each palette stop into one dye. Presses paint with the palette's flat
 * tones rather than points between them, since a midpoint between two
 * distant stops loses chroma and its hue drifts off-palette. Density alone
 * sets how bright dye shines, and every tone already peaks at full. Stops
 * that land on nearly the same hue collapse into one, so the walk never
 * hands two presses in a row the same color.
 */
function paletteDyes(paletteName: string): PaletteDyes {
    const tones = paletteTones(paletteName)
    const colors = new Float32Array(tones.length * 3)
    const hues = new Float32Array(tones.length)
    let count = 0
    for (const [r, g, b] of tones) {
        const hue = hueAngle(r, g, b)
        let distinct = true
        for (let kept = 0; kept < count; kept++) {
            if (hueGap(hues[kept], hue) < DISTINCT_HUE) distinct = false
        }
        if (!distinct) continue
        colors[count * 3] = r
        colors[count * 3 + 1] = g
        colors[count * 3 + 2] = b
        hues[count] = hue
        count++
    }
    return { colors, count, hues }
}

/**
 * Fill `wheel` with fully saturated hues around a full turn, the colors dye
 * is shaded in once it mixes. Yellow is pulled toward gold, since equal red
 * and green reads as a washed-out greenish white on LEDs.
 */
function buildHueWheel(wheel: Float32Array): void {
    const bins = Math.floor(wheel.length / 3)
    for (let i = 0; i < bins; i++) {
        const degrees = (i / bins) * 360
        const sector = Math.floor(degrees / 60)
        const f = degrees / 60 - sector
        let r = 0
        let g = 0
        let b = 0
        if (sector === 0) [r, g, b] = [1, f, 0]
        else if (sector === 1) [r, g, b] = [1 - f, 1, 0]
        else if (sector === 2) [r, g, b] = [0, 1, f]
        else if (sector === 3) [r, g, b] = [0, 1 - f, 1]
        else if (sector === 4) [r, g, b] = [f, 0, 1]
        else [r, g, b] = [1, 0, 1 - f]
        const gold = Math.max(0, 1 - Math.abs(degrees - 60) / 40)
        wheel[i * 3] = r
        wheel[i * 3 + 1] = g * (1 - 0.25 * gold)
        wheel[i * 3 + 2] = b
    }
}

function clamp(value: number, min: number, max: number): number {
    return Math.min(max, Math.max(min, value))
}

/** Seconds until half the dye is gone, from the Linger control's [0.1, 1]. */
function halfLifeSeconds(linger: number): number {
    return 0.6 + linger * linger * 9
}

/**
 * Seconds vorticity confinement keeps working after the last press.
 * Confinement feeds energy back into eddies, and left on it outpaces drag
 * and keeps a faint current turning forever; fading it out lets the water
 * come to rest, sooner at low Swirl and later at high.
 */
function swirlPersistence(swirl: number): number {
    return 1 + swirl * 5
}

export function createStirring(): Stirring {
    let tank: FluidTank | null = null
    let canvasWidth = 0
    let canvasHeight = 0
    let brushScale = 1

    let dyes: PaletteDyes | null = null
    let dyesPalette = ''
    const wheel = new Float32Array(WHEEL_SIZE * 3)
    buildHueWheel(wheel)

    const stirrers: Stirrer[] = []
    for (let i = 0; i < MAX_STIRRERS; i++) {
        stirrers.push({
            active: false,
            age: 0,
            heading: 0,
            hue: 0,
            id: '',
            pressure: 0,
            seen: 0,
            vx: 0,
            vy: 0,
            x: 0,
            y: 0,
        })
    }
    const puffs: Puff[] = []
    for (let i = 0; i < MAX_PUFFS; i++) puffs.push({ heading: 0, hue: 0, pressure: 0, x: 0, y: 0 })
    let puffCount = 0

    const flow: FlowSettings = {
        drag: 0,
        fade: 0,
        fadeFloor: FADE_FLOOR,
        iterations: PRESSURE_SWEEPS,
        vorticity: 0,
    }
    const ambience: AmbienceWash = { alpha: 0, b: 0, g: 0, r: 0 }

    let lastTime = 0
    let started = false
    let frame = 0
    let sincePress = 0
    let resting = true
    let brightness = 1
    /** Dye the walk starts from; device buttons advance it. */
    let phase = 0
    let walk = 0
    let lastDye = -1
    let pair: [number, number] | null = null
    /** Dyes of presses that landed past the stirrer cap and are still down. */
    const waiting = new Map<string, number>()
    let run = 0
    let lastPress = Number.NEGATIVE_INFINITY

    function fit(width: number, height: number): FluidTank {
        if (tank && width === canvasWidth && height === canvasHeight) return tank
        canvasWidth = width
        canvasHeight = height
        const cellsX = clamp(Math.round(Math.sqrt((TARGET_CELLS * width) / Math.max(1, height))), 16, 128)
        const cellsY = clamp(Math.round((cellsX * height) / Math.max(1, width)), 12, 128)
        if (tank && tank.width === cellsX && tank.height === cellsY) return tank

        const previous = tank
        const fresh = createFluidTank(cellsX, cellsY)
        tank = fresh
        brushScale = Math.sqrt((fresh.width * fresh.height) / REFERENCE_CELLS)
        resting = true
        // Held contacts keep their dye and re-anchor in the new grid's cells
        // on their next report, with no motion read across the jump.
        for (const stirrer of stirrers) {
            stirrer.seen = -1
            stirrer.vx = 0
            stirrer.vy = 0
        }
        if (previous) {
            for (let i = 0; i < puffCount; i++) {
                puffs[i].x = 0.5 + ((puffs[i].x - 0.5) * fresh.width) / previous.width
                puffs[i].y = 0.5 + ((puffs[i].y - 0.5) * fresh.height) / previous.height
            }
        }
        return fresh
    }

    /**
     * The next contact's dye hue. One run of presses alternates between two
     * dyes, so fast playing mixes a pair of colors and not the whole palette.
     * Each new run starts one golden step further around the palette's dyes.
     */
    function nextHue(palette: PaletteDyes): number {
        if (pair === null || lastTime - lastPress > PHRASE_GAP_S || run >= RUN_LENGTH) {
            const at = (step: number): number =>
                (phase + Math.floor(((step * PALETTE_STEP) % 1) * palette.count)) % palette.count
            let first = at(walk)
            walk++
            if (first === lastDye && palette.count > 1) first = (first + 1) % palette.count
            let second = at(walk)
            // The new pair differs from the first dye and, where the palette
            // has a third dye to offer, from the pair the last run painted.
            const before = pair
            const stale = (dye: number): boolean =>
                dye === first ||
                (palette.count > 2 && before !== null && before.includes(first) && before.includes(dye))
            for (let tries = 0; tries < palette.count && stale(second); tries++) second = (second + 1) % palette.count
            pair = [first, second]
            run = 0
        }
        lastPress = lastTime
        lastDye = pair[run++ % 2]
        return palette.hues[lastDye]
    }

    /**
     * Bloom heads toward the middle of the canvas, so a pad at the edge of
     * the rig puffs its plume in across the case; a contact near the center
     * takes a golden-angle heading instead.
     */
    function headingFor(nx: number, ny: number): number {
        const dx = 0.5 - nx
        const dy = 0.5 - ny
        if (dx * dx + dy * dy < 0.08 * 0.08) return walk * GOLDEN_ANGLE
        return Math.atan2(dy, dx)
    }

    function findStirrer(id: string): Stirrer | null {
        for (const stirrer of stirrers) {
            if (stirrer.active && stirrer.id === id) return stirrer
        }
        return null
    }

    /**
     * Start a hold in a free slot; past the cap, extra presses still puff but
     * do not stir. `hue` is the dye the press already took, or null for a
     * hold that never landed here and takes the next one.
     */
    function startStirrer(
        live: FluidTank,
        palette: PaletteDyes,
        id: string,
        nx: number,
        ny: number,
        pressure: number,
        hue: number | null,
    ): Stirrer | null {
        let stirrer = findStirrer(id)
        if (!stirrer) {
            for (const candidate of stirrers) {
                if (!candidate.active) {
                    stirrer = candidate
                    break
                }
            }
        }
        if (!stirrer) return null
        stirrer.active = true
        stirrer.id = id
        stirrer.x = clamp(0.5 + nx * live.width, 1, live.width)
        stirrer.y = clamp(0.5 + ny * live.height, 1, live.height)
        stirrer.vx = 0
        stirrer.vy = 0
        stirrer.pressure = pressure
        stirrer.heading = headingFor(nx, ny)
        stirrer.hue = hue ?? nextHue(palette)
        stirrer.age = 0
        stirrer.seen = frame
        return stirrer
    }

    function queuePuff(x: number, y: number, pressure: number, hue: number, heading: number): void {
        if (puffCount >= MAX_PUFFS) return
        const puff = puffs[puffCount++]
        puff.x = x
        puff.y = y
        puff.pressure = pressure
        puff.hue = hue
        puff.heading = heading
    }

    /** Follow a held contact, smoothing its motion so sparse surface reports do not jitter the push. */
    function track(stirrer: Stirrer, live: FluidTank, nx: number, ny: number, pressure: number, dt: number): void {
        const x = clamp(0.5 + nx * live.width, 1, live.width)
        const y = clamp(0.5 + ny * live.height, 1, live.height)
        if (dt > 0 && stirrer.seen === frame - 1) {
            const follow = 1 - Math.exp(-dt / MOTION_SMOOTHING_S)
            stirrer.vx += ((x - stirrer.x) / dt - stirrer.vx) * follow
            stirrer.vy += ((y - stirrer.y) / dt - stirrer.vy) * follow
            stirrer.age += dt
        }
        stirrer.x = x
        stirrer.y = y
        stirrer.pressure = pressure
        stirrer.seen = frame
    }

    function brushRadius(pressure: number): number {
        return BRUSH_RADIUS * brushScale * (0.7 + 0.6 * pressure)
    }

    function brushDensity(pressure: number, strength: number): number {
        return DYE_PEAK * (0.45 + 0.55 * pressure) * (0.4 + 0.6 * strength)
    }

    /** One sim step of a held contact: dye under it, drag along its motion, a bloom while it sits still. */
    function stir(live: FluidTank, stirrer: Stirrer, dt: number, settings: StirSettings): void {
        const { bloom, strength } = settings
        // Pads that report no pressure still paint at a usable density.
        const pressure = 0.35 + 0.65 * stirrer.pressure
        // A held press swells as it blooms, so even a pad that never moves keeps spreading.
        const swell = 1 + bloom * 0.7 * (1 - Math.exp(-stirrer.age / 1.4))
        const radius = brushRadius(pressure) * swell
        injectDye(
            live,
            stirrer.x,
            stirrer.y,
            radius,
            brushDensity(pressure, strength),
            stirrer.hue,
            1 - Math.exp(-dt * DYE_RATE * (0.3 + strength)),
        )

        const speed = Math.sqrt(stirrer.vx * stirrer.vx + stirrer.vy * stirrer.vy)
        const moving = Math.min(1, speed / (DRAG_SPEED * brushScale))
        if (moving > 0) {
            const cap = (MAX_STIR_SPEED * brushScale) / Math.max(speed, MAX_STIR_SPEED * brushScale)
            stirVelocity(
                live,
                stirrer.x,
                stirrer.y,
                radius * PUSH_SPREAD,
                stirrer.vx * cap,
                stirrer.vy * cap,
                moving * (1 - Math.exp(-dt * FOLLOW_RATE * (0.4 + 0.6 * strength))),
            )
        }

        const still = 1 - moving
        if (bloom > 0 && still > 0) {
            // The jet sways, so after projection it sheds curls to either
            // side instead of drawing one straight stream.
            const sway = stirrer.heading + 0.8 * Math.sin(stirrer.age * 1.7 + stirrer.hue)
            const jet = BLOOM_SPEED * brushScale * bloom * (0.6 + 0.4 * pressure)
            stirVelocity(
                live,
                stirrer.x,
                stirrer.y,
                radius * PUSH_SPREAD,
                Math.cos(sway) * jet,
                Math.sin(sway) * jet,
                still * (1 - Math.exp(-dt * BLOOM_RATE)),
            )
        }
    }

    /**
     * A landing contact throws a burst of dye and a jet. The pressure
     * projection turns the jet into a counter-rotating vortex pair, which is
     * what rolls the dye up into a mushroom plume.
     */
    function throwPuff(live: FluidTank, puff: Puff, settings: StirSettings): void {
        const pressure = 0.35 + 0.65 * puff.pressure
        const radius = brushRadius(pressure) * 1.25
        injectDye(live, puff.x, puff.y, radius, brushDensity(pressure, settings.strength), puff.hue, 0.85)
        if (settings.bloom <= 0) return
        const jet = PUFF_SPEED * brushScale * settings.bloom * (0.6 + 0.4 * pressure)
        stirVelocity(
            live,
            puff.x,
            puff.y,
            radius * PUSH_SPREAD,
            Math.cos(puff.heading) * jet,
            Math.sin(puff.heading) * jet,
            0.85,
        )
    }

    function advance(time: number, contacts: ContactFrame, settings: StirSettings): void {
        const live = tank ?? fit(canvasWidth, canvasHeight)
        if (!dyes || settings.palette !== dyesPalette) {
            dyes = paletteDyes(settings.palette)
            dyesPalette = settings.palette
            lastDye = -1
            pair = null
        }
        const palette = dyes
        brightness = settings.brightness

        // A stalled frame is clamped, then split into short substeps below.
        const dt = started ? clamp(time - lastTime, 0, MAX_FRAME_S) : 0
        lastTime = time
        started = true
        frame++

        for (let i = 0; i < contacts.buttonPresses; i++) {
            phase = (phase + 1) % palette.count
            // The next press after a step paints in the new base color, the
            // one the ambience is already breathing.
            walk = 0
            lastDye = -1
            pair = null
        }

        // A press can lift and land again inside one frame. Landing on a
        // press that is still stirring uses up its lift, so the new landing
        // stirs on instead of being stopped by the lift that came before it.
        const { lifts } = contacts
        let spent: Set<number> | null = null
        for (const strike of contacts.strikes) {
            if (findStirrer(strike.id)) {
                const used = spent
                const lift = lifts.findIndex((entry, i) => entry.id === strike.id && !used?.has(i))
                if (lift >= 0) {
                    spent ??= new Set()
                    spent.add(lift)
                }
            }
            const hue = nextHue(palette)
            const stirrer = startStirrer(live, palette, strike.id, strike.nx, strike.ny, strike.pressure, hue)
            // A press past the cap keeps its dye for the slot it is waiting on.
            if (stirrer) waiting.delete(strike.id)
            else waiting.set(strike.id, hue)
            // Puffing from the strike itself means a tap that lands and lifts
            // between two frames still blooms.
            queuePuff(
                stirrer ? stirrer.x : clamp(0.5 + strike.nx * live.width, 1, live.width),
                stirrer ? stirrer.y : clamp(0.5 + strike.ny * live.height, 1, live.height),
                strike.pressure,
                hue,
                stirrer ? stirrer.heading : headingFor(strike.nx, strike.ny),
            )
        }
        // A lift just stops the stirring; the dye already in the tank keeps
        // drifting.
        for (let i = 0; i < lifts.length; i++) {
            const stirrer = spent?.has(i) ? null : findStirrer(lifts[i].id)
            if (stirrer) stirrer.active = false
        }

        for (const hold of contacts.holds) {
            // A hold already underway when the effect loaded joins without a
            // puff, and one that waited for a slot joins in the dye it landed in.
            const stirrer =
                findStirrer(hold.id) ??
                startStirrer(live, palette, hold.id, hold.nx, hold.ny, hold.pressure, waiting.get(hold.id) ?? null)
            if (stirrer) {
                waiting.delete(hold.id)
                track(stirrer, live, hold.nx, hold.ny, hold.pressure, dt)
            }
        }
        if (waiting.size > 0) {
            for (const id of waiting.keys()) {
                if (!contacts.holds.some((hold) => hold.id === id)) waiting.delete(id)
            }
        }
        let stirring = 0
        for (const stirrer of stirrers) {
            if (stirrer.active && stirrer.seen !== frame) stirrer.active = false
            if (stirrer.active) stirring++
        }

        // ── Flow ──
        if (stirring > 0 || puffCount > 0) sincePress = 0
        else sincePress += dt
        flow.vorticity = MAX_VORTICITY * settings.swirl * Math.exp(-sincePress / swirlPersistence(settings.swirl))
        flow.drag = 0.15 + (1 - settings.swirl) * 0.9
        flow.fade = Math.LN2 / halfLifeSeconds(settings.linger)

        // A clear, still tank has nothing to simulate, which keeps an idle
        // overlay nearly free.
        const wasResting = resting
        resting = stirring === 0 && puffCount === 0 && isAtRest(live, REST_SPEED)
        if (resting && !wasResting) stillWater(live)
        if (!resting && dt > 0) {
            const substeps = Math.min(MAX_SUBSTEPS, Math.ceil(dt / MAX_STEP_S))
            const step = Math.min(MAX_STEP_S, dt / substeps)
            for (let n = 0; n < substeps; n++) {
                if (n === 0) {
                    for (let i = 0; i < puffCount; i++) throwPuff(live, puffs[i], settings)
                    puffCount = 0
                }
                for (const stirrer of stirrers) {
                    if (stirrer.active) stir(live, stirrer, step, settings)
                }
                stepFluid(live, step, flow)
            }
        }

        ambience.alpha = 0
        if (settings.ambience > 0) {
            const breath = 0.5 + 0.5 * Math.sin(time * 1.6)
            const idle = settings.ambience * breath * (contacts.holds.length > 0 ? 0.5 : 1)
            const alpha = (idle * 0.3) ** 0.8 * settings.brightness * HEADROOM
            if (alpha >= 0.002) {
                const entry = (phase % palette.count) * 3
                ambience.r = Math.round(palette.colors[entry] * 255)
                ambience.g = Math.round(palette.colors[entry + 1] * 255)
                ambience.b = Math.round(palette.colors[entry + 2] * 255)
                ambience.alpha = alpha
            }
        }
    }

    function shade(out: Uint8ClampedArray): number {
        if (!tank) return 0
        return shadeDye(tank, wheel, out, brightness * HEADROOM)
    }

    return {
        get activeContacts() {
            let count = 0
            for (const stirrer of stirrers) if (stirrer.active) count++
            return count
        },
        advance,
        ambience,
        fit,
        get resting() {
            return resting
        },
        shade,
    }
}
