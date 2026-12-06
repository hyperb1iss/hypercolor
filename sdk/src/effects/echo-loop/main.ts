import type { DrawFn } from 'hypercolor'
import { audio, canvas, combo, getInputData, num, samplePalette } from 'hypercolor'

import type { Listen } from '../_shared/contacts'
import { createContacts, LISTEN_CHOICES, LISTEN_TOOLTIP } from '../_shared/contacts'
import type { BeatSource, Hit, LoopClock } from './loop'
import {
    BEATS_PER_BAR,
    clearHits,
    createHitPool,
    createLoopClock,
    ghostGain,
    hitAge,
    hitLoop,
    hitPass,
    hitWeight,
    loopBeatsFor,
    loopPosition,
    PRUNE_LEVEL,
    playContacts,
    pruneHits,
    replayHold,
    resizeLoop,
    stepLoopClock,
} from './loop'

const PALETTES = ['SilkCircuit', 'Aurora', 'Cyberpunk', 'Vaporwave', 'Ocean', 'Ice', 'Fire', 'Sunset']
const SYNC_MODES = ['Audio Beat', 'Fixed BPM']
const LOOP_LENGTHS = ['1 Bar', '2 Bars', '4 Bars']
const LOOP_BARS = [1, 2, 4]

/**
 * Palette positions baked into sprites. A hit's hue snaps to the nearest,
 * which is finer than a ghost's per-pass hue drift.
 */
const HUE_STEPS = 32
const SPRITE_SIZE = 64
/** Inner edge of the ring sprite's soft band, as a share of its outer radius. */
const RING_INNER = 0.55

/** Alpha profile of the bloom: a hot core that falls off fast, for a percussive point of light. */
const BLOOM_PROFILE: readonly (readonly [number, number])[] = [
    [0, 1],
    [0.22, 0.8],
    [0.5, 0.36],
    [0.78, 0.1],
    [1, 0],
]
/** A soft symmetric band, so the ring glides across sparse LEDs instead of flickering between them. */
const RING_PROFILE: readonly (readonly [number, number])[] = [
    [0, 0],
    [0.55, 1],
    [1, 0],
]

/** Seconds the landing flash takes to die away, and how long it holds its peak first. */
const FLASH_S = 0.3
const FLASH_HOLD_S = 0.045
/** Seconds the ring takes to expand and fade; short and local, a snap rather than a wave. */
const RING_S = 0.4
/** Seconds a hold's glow takes to let go after the hold ends. */
const RELEASE_S = 0.26
/** Holds shorter than this read as taps, so they throw no release ring. */
const LIFT_MIN_S = 0.2
/**
 * Palette shift per replayed pass, so older layers read as history. It
 * stops after a few passes so a long-lived pattern drifts rather than
 * cycling the whole palette.
 */
const HUE_DRIFT = 0.045
const HUE_DRIFT_PASSES = 6
/** Palette step for each new take, so a cleared loop starts in fresh color. */
const TAKE_HUE_STEP = 1 / 6

/** Seconds a playhead pulse lasts, and its level on a beat, a bar line, and the loop wrap. */
const CUE_S = 0.2
const CUE_BEAT = 0.22
const CUE_BAR = 0.4
const CUE_LOOP = 0.75

/**
 * Additive headroom: one light source tops out here so overlapping hits and
 * their echoes can sum under `lighter` compositing without any single one
 * clipping toward white on the LEDs.
 */
const HEADROOM = 0.8
/** Draw calls dimmer than this are invisible after quantization, so they are skipped. */
const ALPHA_FLOOR = 0.004

/**
 * Hits accumulate in a light buffer at this fraction of the canvas, then
 * reach the canvas in one smoothed upscale. Every light here is a soft
 * falloff wider than an LED, so the buffer loses nothing the sampler could
 * show, while a full loop replaying at once costs a sixteenth of the
 * blended pixels it would at full size.
 */
const LIGHT_SCALE = 0.25

/** Sprites baked for one palette position. */
interface HueSprites {
    bloom: HTMLCanvasElement
    ring: HTMLCanvasElement
}

/** Highest min-to-max channel ratio a light keeps, the LED whiteness ceiling. */
const MAX_WHITENESS = 0.25
/** Palette stops dimmer than this carry no usable hue. */
const DARK_STOP = 0.02

/**
 * Strip a palette color's white component and lift it to full value, so
 * pastel stops and the grey crossings between complementary stops still
 * read as a saturated hue on point-source LEDs. Most of the white goes, as
 * in Touch Ripple, and more where a stop would still wash out. Intensity
 * rides in alpha, so dropping the palette's own darkness loses nothing.
 */
function vivid([r, g, b]: [number, number, number]): [number, number, number] {
    const max = Math.max(r, g, b)
    const min = Math.min(r, g, b)
    const floor = Math.min(min, Math.max(min * 0.85, (min - MAX_WHITENESS * max) / (1 - MAX_WHITENESS)))
    const span = max - floor
    if (span <= 1e-6) return [1, 1, 1]
    return [(r - floor) / span, (g - floor) / span, (b - floor) / span]
}

function wrap01(t: number): number {
    return t - Math.floor(t)
}

/**
 * A vivid palette color at `t`, wrapping around the palette's ends. A stop
 * too dark to carry a hue (Fire opens on black) borrows the palette's
 * midpoint, so no spot on the surface plays an invisible hit.
 */
function hue(paletteName: string, t: number): [number, number, number] {
    const sample = samplePalette(paletteName, wrap01(t))
    if (Math.max(sample[0], sample[1], sample[2]) < DARK_STOP) return vivid(samplePalette(paletteName, 0.5))
    return vivid(sample)
}

function css([r, g, b]: [number, number, number], alpha: number): string {
    return `rgba(${Math.round(r * 255)},${Math.round(g * 255)},${Math.round(b * 255)},${alpha})`
}

function smoothstep(edge0: number, edge1: number, x: number): number {
    const t = Math.max(0, Math.min(1, (x - edge0) / (edge1 - edge0)))
    return t * t * (3 - 2 * t)
}

function easeOutCubic(t: number): number {
    return 1 - (1 - t) ** 3
}

/**
 * Bake one radial sprite with the color held constant and intensity in
 * alpha, so its falloff fades to the same hue instead of through grey.
 */
function bakeSprite(
    sprite: HTMLCanvasElement,
    rgb: [number, number, number],
    profile: readonly (readonly [number, number])[],
    inner: number,
): void {
    const g = sprite.getContext('2d')
    if (!g) return
    const c = SPRITE_SIZE / 2
    g.clearRect(0, 0, SPRITE_SIZE, SPRITE_SIZE)
    const gradient = g.createRadialGradient(c, c, c * inner, c, c, c)
    for (const [stop, alpha] of profile) gradient.addColorStop(stop, css(rgb, alpha))
    g.fillStyle = gradient
    g.fillRect(0, 0, SPRITE_SIZE, SPRITE_SIZE)
}

function spriteCanvas(): HTMLCanvasElement {
    const sprite = document.createElement('canvas')
    sprite.width = SPRITE_SIZE
    sprite.height = SPRITE_SIZE
    return sprite
}

/** Draw a sprite centered on a point; `radius` lands on the sprite's falloff edge. */
function drawLight(
    ctx: CanvasRenderingContext2D,
    sprite: HTMLCanvasElement,
    x: number,
    y: number,
    radius: number,
    alpha: number,
): void {
    if (alpha <= ALPHA_FLOOR || radius < 1) return
    ctx.globalAlpha = Math.min(1, alpha)
    ctx.drawImage(sprite, x - radius, y - radius, radius * 2, radius * 2)
}

export default canvas(
    'Echo Loop',
    {
        palette: combo('Palette', PALETTES, {
            default: 'SilkCircuit',
            group: 'Color',
            tooltip:
                'Chromatic scheme for hits and their echoes. Each cleared loop starts the next take in fresh color.',
        }),
        syncMode: combo('Sync', SYNC_MODES, {
            default: 'Audio Beat',
            group: 'Loop',
            tooltip:
                'Audio Beat locks the loop to the music once a steady beat is heard and holds the learned tempo through short dropouts. Fixed BPM ignores audio and runs at the BPM below.',
        }),
        bpm: num('BPM', [60, 180], 120, {
            group: 'Loop',
            step: 1,
            tooltip:
                'Loop tempo in Fixed BPM mode, and the tempo Audio Beat falls back to when no steady beat is heard.',
        }),
        loopLength: combo('Loop Length', LOOP_LENGTHS, {
            default: '2 Bars',
            group: 'Loop',
            tooltip: 'How many bars of four beats the loop holds before it replays.',
        }),
        feedback: num('Feedback', [0, 100], 75, {
            group: 'Loop',
            step: 1,
            tooltip:
                'How much of each echo survives into the next pass. At 0 every hit echoes once; near 100 a pattern keeps grooving for a long time. Press any device button to clear the loop.',
        }),
        hitSize: num('Hit Size', [1, 10], 5, {
            group: 'Touch',
            step: 0.5,
            tooltip: 'Size of the flash and ring each hit throws. Harder touches make a hit bigger and brighter.',
        }),
        playhead: num('Playhead Cue', [0, 100], 20, {
            group: 'Ambience',
            step: 1,
            tooltip:
                'Faint pulse on every beat, stronger on each bar and on the loop wrap, to help you play in time. At 0 nothing lights between hits.',
        }),
        listen: combo('Listen To', [...LISTEN_CHOICES], {
            default: 'Everything',
            group: 'Input',
            tooltip: LISTEN_TOOLTIP,
        }),
        brightness: num('Brightness', [10, 100], 85, {
            group: 'Ambience',
            step: 1,
            tooltip: 'Master output ceiling.',
        }),
    },
    () => {
        const contacts = createContacts()
        const pool = createHitPool()
        const beat: BeatSource = { beatConfidence: 0, beatPhase: 0, levelLinear: 0, tempo: 120 }
        const sprites: HueSprites[] = []
        const cueColors: string[] = []
        let clock: LoopClock | null = null
        let bakedPalette = ''
        let lastTime = -1
        let frame = 0
        let takeHue = 0

        // Per-frame values shared with renderHit, so the per-hit path takes
        // no argument bundle and allocates nothing.
        let beatsNow = 0
        let loopBeats = 8
        let secPerBeat = 0.5
        let feedback = 0.75
        let baseRadius = 1
        let brightness = 1
        let width = 1
        let height = 1
        let light: CanvasRenderingContext2D | null = null
        let lightUnavailable = false

        /** Rebake every sprite for a new palette, reusing the canvases. */
        function bake(paletteName: string): void {
            for (let i = 0; i < HUE_STEPS; i++) {
                if (!sprites[i]) sprites[i] = { bloom: spriteCanvas(), ring: spriteCanvas() }
                const rgb = hue(paletteName, i / HUE_STEPS)
                bakeSprite(sprites[i].bloom, rgb, BLOOM_PROFILE, 0)
                bakeSprite(sprites[i].ring, rgb, RING_PROFILE, RING_INNER)
                cueColors[i] = css(rgb, 1)
            }
            bakedPalette = paletteName
        }

        /** The light buffer sized for this canvas, or `null` when no 2D context is available. */
        function lightBuffer(W: number, H: number): CanvasRenderingContext2D | null {
            const bw = Math.max(1, Math.ceil(W * LIGHT_SCALE))
            const bh = Math.max(1, Math.ceil(H * LIGHT_SCALE))
            if (!light) {
                if (lightUnavailable) return null
                light = document.createElement('canvas').getContext('2d')
                lightUnavailable = light === null
                if (!light) return null
            }
            if (light.canvas.width !== bw || light.canvas.height !== bh) {
                light.canvas.width = bw
                light.canvas.height = bh
                light.imageSmoothingEnabled = true
            }
            return light
        }

        /** Palette position of a landing: the take's base color, shifted across the surface. */
        function tint(nx: number, ny: number): number {
            return takeHue + nx * 0.35 + ny * 0.15
        }

        function hueIndex(t: number): number {
            return Math.round(wrap01(t) * HUE_STEPS) % HUE_STEPS
        }

        function lightAlpha(intensity: number): number {
            return Math.max(0, Math.min(1, intensity)) ** 0.8 * brightness * HEADROOM
        }

        function renderHit(ctx: CanvasRenderingContext2D, hit: Hit): void {
            const pass = hitPass(hit, beatsNow, loopBeats)
            const gain = hitWeight(hit) * ghostGain(pass, feedback)
            if (gain < PRUNE_LEVEL) return
            const age = hitAge(hit, beatsNow, loopBeats)
            const ageS = age * secPerBeat
            // A held press glows as long as it is down. On the pass it
            // lifted, the glow lets go from the lift itself; every
            // later pass replays the recorded hold, at the current tempo.
            const releasing = !hit.live && pass === 0
            const replayS = replayHold(hit, loopBeats) * secPerBeat
            const holdS = hit.live ? ageS : releasing ? (hit.liftAt - beatsNow + age) * secPerBeat : replayS
            const hasLift = hit.lift && replayS >= LIFT_MIN_S
            const endS = Math.max(RING_S, holdS > 0 ? holdS + RELEASE_S : 0, hasLift ? holdS + RING_S : 0)
            if (!hit.live && ageS >= endS) return
            // A hold that outlasted a loop landed loops before it lifted, so
            // the pass it lifted on carries no landing flash or swell.
            const landing = !releasing || hitLoop(hit, beatsNow, loopBeats) === 0

            const set = sprites[hueIndex(hit.hue + Math.min(pass, HUE_DRIFT_PASSES) * HUE_DRIFT)]
            const x0 = hit.x0 * (width - 1) + 0.5
            const y0 = hit.y0 * (height - 1) + 0.5
            const pressure = hit.pressure

            // ── Landing flash: full at once, gone in a blink ──
            if (landing && ageS < FLASH_S) {
                const t = ageS / FLASH_S
                // Peak held for a few frames so even a slow render tier lands
                // one frame at full strength before the decay.
                const flash = (ageS < FLASH_HOLD_S ? 1 : 1 - (ageS - FLASH_HOLD_S) / (FLASH_S - FLASH_HOLD_S)) ** 2
                const radius = baseRadius * (0.75 + pressure * 0.4) * (1.08 - t * 0.3)
                const alpha = lightAlpha(flash * gain)
                drawLight(ctx, set.bloom, x0, y0, radius, alpha)
                // A second, tighter pass of the same hue saturates the peak
                // channel at the center: a hot core without washing to white.
                drawLight(ctx, set.bloom, x0, y0, radius * 0.45, alpha)
            }

            // ── Snap ring: a short, crisp burst that stays local ──
            if (landing && ageS < RING_S) {
                const t = ageS / RING_S
                const radius = baseRadius * (0.7 + easeOutCubic(t) * 1.7)
                drawLight(ctx, set.ring, x0, y0, radius, lightAlpha((1 - t) ** 1.6 * 0.65 * gain))
            }

            // ── Hold glow: swells in as the flash dies, follows the hold's path ──
            if (holdS > 0 && ageS < holdS + RELEASE_S) {
                const progress = hit.live || releasing ? 1 : Math.min(1, ageS / holdS)
                const x = (hit.x0 + (hit.x1 - hit.x0) * progress) * (width - 1) + 0.5
                const y = (hit.y0 + (hit.y1 - hit.y0) * progress) * (height - 1) + 0.5
                const release = ageS <= holdS ? 1 : (1 - (ageS - holdS) / RELEASE_S) ** 2
                const swell = landing ? smoothstep(0.04, FLASH_S, ageS) : 1
                const intensity = (0.75 + pressure * 0.25) * swell * release * gain
                drawLight(ctx, set.bloom, x, y, baseRadius * (1.0 + pressure * 0.5), lightAlpha(intensity))
            }

            // ── Release ring where the press lifted ──
            if (hasLift && ageS >= holdS && ageS < holdS + RING_S) {
                const t = (ageS - holdS) / RING_S
                const x1 = hit.x1 * (width - 1) + 0.5
                const y1 = hit.y1 * (height - 1) + 0.5
                const radius = baseRadius * (0.45 + easeOutCubic(t) * 1.3)
                drawLight(ctx, set.ring, x1, y1, radius, lightAlpha((1 - t) ** 1.6 * 0.42 * gain))
            }
        }

        const draw: DrawFn = (ctx, time, controls) => {
            const W = ctx.canvas.width
            const H = ctx.canvas.height
            const paletteName = controls.palette as string
            // num() controls arrive as raw authoring values.
            const fallbackBpm = controls.bpm as number // [60, 180]
            const hitSize = controls.hitSize as number // [1, 10]
            const cue = (controls.playhead as number) / 100 // [0, 1]
            const lengthIndex = LOOP_LENGTHS.indexOf(controls.loopLength as string)
            const bars = LOOP_BARS[lengthIndex >= 0 ? lengthIndex : 1]

            if (paletteName !== bakedPalette) bake(paletteName)
            clock ??= createLoopClock(fallbackBpm)

            // The clock clamps the step, so a stalled frame cannot leap the loop.
            const dt = lastTime < 0 ? 0 : time - lastTime
            lastTime = time
            let source: BeatSource | null = null
            if (controls.syncMode === 'Audio Beat') {
                const analysis = audio()
                beat.beatConfidence = analysis.beatConfidence
                beat.beatPhase = analysis.beatPhase
                beat.levelLinear = analysis.levelLinear
                beat.tempo = analysis.tempo
                source = beat
            }
            stepLoopClock(clock, dt, fallbackBpm, source)

            beatsNow = clock.beats
            const nextLoopBeats = loopBeatsFor(bars)
            resizeLoop(pool, beatsNow, loopBeats, nextLoopBeats)
            loopBeats = nextLoopBeats
            secPerBeat = 60 / clock.bpm
            feedback = (controls.feedback as number) / 100
            baseRadius = Math.min(W, H) * (0.06 + (hitSize / 10) * 0.16)
            brightness = (controls.brightness as number) / 100
            width = W
            height = H

            const presses = contacts.read(getInputData(), time, W, H, controls.listen as Listen)
            // Device buttons clear the loop before this frame's presses play,
            // so a hit landing with the clear starts the next take.
            for (let i = 0; i < presses.buttonPresses; i++) {
                clearHits(pool)
                takeHue = wrap01(takeHue + TAKE_HUE_STEP)
            }
            frame += 1
            playContacts(pool, presses, beatsNow, loopBeats, feedback, frame, tint)
            pruneHits(pool, beatsNow, loopBeats, feedback)

            // ── Clean frame: unlit pixels stay pure black, so an additive
            // overlay layer adds nothing where no hit is playing ──
            ctx.globalCompositeOperation = 'source-over'
            ctx.globalAlpha = 1
            ctx.fillStyle = '#000'
            ctx.fillRect(0, 0, W, H)
            ctx.globalCompositeOperation = 'lighter'

            // ── Playhead cue: a faint wash on each beat in the take's base color.
            // One steady hue, so the wash never mixes toward white with the hits. ──
            if (cue > 0) {
                const position = loopPosition(clock, loopBeats)
                const beatIndex = Math.floor(position)
                const ageS = (position - beatIndex) * secPerBeat
                if (ageS < CUE_S) {
                    const level = beatIndex === 0 ? CUE_LOOP : beatIndex % BEATS_PER_BAR === 0 ? CUE_BAR : CUE_BEAT
                    const alpha = lightAlpha(cue * level * (1 - ageS / CUE_S) ** 2)
                    if (alpha > ALPHA_FLOOR) {
                        ctx.globalAlpha = alpha
                        ctx.fillStyle = cueColors[hueIndex(takeHue)]
                        ctx.fillRect(0, 0, W, H)
                    }
                }
            }

            // ── Hits: live ones at full strength, ghosts replaying beneath.
            // Drawn in canvas coordinates through the buffer's scale. ──
            const target = lightBuffer(W, H) ?? ctx
            if (target !== ctx) {
                target.setTransform(1, 0, 0, 1, 0, 0)
                target.globalCompositeOperation = 'source-over'
                target.clearRect(0, 0, target.canvas.width, target.canvas.height)
                target.setTransform(target.canvas.width / W, 0, 0, target.canvas.height / H, 0, 0)
                target.globalCompositeOperation = 'lighter'
            }
            for (let i = 0; i < pool.count; i++) renderHit(target, pool.hits[i])
            if (target !== ctx) {
                ctx.globalAlpha = 1
                ctx.drawImage(target.canvas, 0, 0, W, H)
            }

            ctx.globalAlpha = 1
            ctx.globalCompositeOperation = 'source-over'
        }
        return draw
    },
    {
        audio: true,
        input: true,
        category: 'interactive',
        description:
            'A light looper you play with taps, clicks, and keys: every hit flashes where it lands, and the loop replays it as a fading echo on each pass, locked to the music when a steady beat is heard. Held presses record their glow. Press a device button to clear the loop.',
        presets: [
            {
                controls: {
                    palette: 'SilkCircuit',
                    syncMode: 'Audio Beat',
                    bpm: 120,
                    loopLength: '2 Bars',
                    feedback: 75,
                    hitSize: 5,
                    playhead: 20,
                    brightness: 85,
                },
                description: 'Purple and cyan hits over a two-bar loop locked to the music, the house look.',
                name: 'SilkCircuit',
            },
            {
                controls: {
                    palette: 'SilkCircuit',
                    syncMode: 'Audio Beat',
                    bpm: 120,
                    loopLength: '2 Bars',
                    feedback: 75,
                    hitSize: 5,
                    playhead: 0,
                    brightness: 85,
                },
                description: 'No playhead light at all, so only hits ever light, for layering over another effect.',
                name: 'Overlay',
            },
            {
                controls: {
                    palette: 'Ocean',
                    syncMode: 'Audio Beat',
                    bpm: 90,
                    loopLength: '4 Bars',
                    feedback: 92,
                    hitSize: 7,
                    playhead: 15,
                    brightness: 75,
                },
                description:
                    'Wide hits on a long loop whose echoes hang on for dozens of passes, for slow layered builds.',
                name: 'Dub Echo',
            },
            {
                controls: {
                    palette: 'Cyberpunk',
                    syncMode: 'Fixed BPM',
                    bpm: 128,
                    loopLength: '1 Bar',
                    feedback: 55,
                    hitSize: 3.5,
                    playhead: 40,
                    brightness: 95,
                },
                description: 'A tight one-bar loop of small magenta snaps at 128 BPM, for finger drumming a beat.',
                name: 'Drum Machine',
            },
        ],
    },
)
