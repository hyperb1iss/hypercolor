import { combo, effect, getInputData, num } from 'hypercolor'

import type { Listen } from '../_shared/contacts'
import { createContacts, LISTEN_CHOICES, LISTEN_TOOLTIP } from '../_shared/contacts'
import type { Tone } from '../_shared/tones'
import { MASK_PALETTE, OVERLAY_PALETTES, paletteTones, toneAt } from '../_shared/tones'
import shader from './fragment.glsl'

const MAX_EMITTERS = 8
/** Peak amplitude of one emitter at full pressure. A lighter press draws slightly thinner bands. */
const PEAK_AMP = 0.92

/** One wave source. It emits from `born` until `releasedAt`, then its train travels on alone. */
interface Emitter {
    id: string
    nx: number
    ny: number
    pressure: number
    born: number
    releasedAt: number | null
    /** Which of the two tones this press draws in. */
    second: boolean
}

/**
 * The second tone: the next palette tone that is clearly a different color
 * from the first, so two crossing presses never read as one.
 */
function secondTone(tones: readonly Tone[], index: number): Tone {
    const band = toneAt(tones, index)
    let farthest = band
    let farthestDistance = 0
    for (let step = 1; step < tones.length; step++) {
        const candidate = toneAt(tones, index + step)
        const distance = Math.hypot(candidate[0] - band[0], candidate[1] - band[1], candidate[2] - band[2])
        if (distance >= 0.4) return candidate
        if (distance > farthestDistance) {
            farthest = candidate
            farthestDistance = distance
        }
    }
    return farthest
}

export default effect(
    'Interference',
    shader,
    {
        palette: combo('Palette', [...OVERLAY_PALETTES], {
            default: 'SilkCircuit',
            group: 'Color',
            tooltip:
                'Two flat tones, and each new press takes the other one. Device buttons step through the palette. White turns the bands into windows for a Multiply or Luma Reveal layer.',
        }),
        wavelength: num('Wavelength', [8, 60], 16, {
            group: 'Waves',
            step: 1,
            tooltip: 'Distance from one band to the next. Wider bands read better on sparse LEDs.',
        }),
        waveSpeed: num('Wave Speed', [1, 10], 5, {
            group: 'Waves',
            step: 0.5,
            tooltip: 'How fast bands travel out from each press.',
        }),
        reach: num('Reach', [10, 100], 50, {
            group: 'Waves',
            step: 1,
            tooltip: 'How far a wave carries before its bands thin out and vanish.',
        }),
        listen: combo('Listen To', [...LISTEN_CHOICES], {
            default: 'Everything',
            group: 'Input',
            tooltip: LISTEN_TOOLTIP,
        }),
        brightness: num('Brightness', [10, 100], 85, {
            group: 'Output',
            step: 1,
            tooltip: 'Master output ceiling.',
        }),
    },
    {
        category: 'interactive',
        description:
            'Hold a key, a pad, or a finger down and it sends crisp rings of light rolling out across the rig. Hold two at once and their rings cancel where they cross, weaving a shifting two-color moire. Let go and the last rings travel off, leaving the rig dark so it layers over any other effect.',
        frame: (() => {
            const contacts = createContacts()
            const emitters: Emitter[] = []
            const packed = new Float32Array(MAX_EMITTERS * 4)
            const amps = new Float32Array(MAX_EMITTERS)
            let toneStep = 0
            let nextSecond = false
            let emittersLocation: WebGLUniformLocation | null | undefined
            let ampsLocation: WebGLUniformLocation | null | undefined

            return (ctx, time) => {
                const { gl } = ctx
                if (emittersLocation === undefined) {
                    emittersLocation = gl.getUniformLocation(ctx.program, 'uEmitters')
                    ampsLocation = gl.getUniformLocation(ctx.program, 'uEmitterAmps')
                }

                const controls = ctx.controls
                const aspect = ctx.width / Math.max(1, ctx.height)
                // num() controls arrive as raw authoring values. Distances are
                // authored against canvas width and drawn in canvas-height units.
                const wavelength = ((controls.wavelength as number) / 100) * aspect
                const speed = (controls.waveSpeed as number) * 0.18 * aspect
                const reach = (0.15 + ((controls.reach as number) / 100) * 1.05) * aspect
                const brightness = (controls.brightness as number) / 100

                const frame = contacts.read(getInputData(), time, ctx.width, ctx.height, controls.listen as Listen)
                toneStep += frame.buttonPresses

                // A train always ends on the back of a crest: emission runs on
                // to the next odd number of half periods. The shortest tap
                // still sends one whole band, and no train trails an unseen
                // trough that would carve slivers out of the others.
                const halfPeriod = wavelength / (2 * speed)
                const release = (emitter: Emitter): void => {
                    if (emitter.releasedAt !== null) return
                    let bands = Math.max(1, Math.ceil((time - emitter.born) / halfPeriod - 1e-6))
                    if (bands % 2 === 0) bands += 1
                    emitter.releasedAt = emitter.born + bands * halfPeriod
                }
                const live = (id: string): Emitter | undefined =>
                    emitters.find((emitter) => emitter.id === id && emitter.releasedAt === null)

                // Every slot emitting means a new press waits its turn. Evicting
                // a held emitter would only restart its train every frame.
                const full = (): boolean =>
                    emitters.length >= MAX_EMITTERS && emitters.every((emitter) => emitter.releasedAt === null)
                for (const strike of frame.strikes) {
                    const previous = live(strike.id)
                    if (previous) release(previous)
                    if (full()) continue
                    emitters.push({
                        born: time,
                        id: strike.id,
                        nx: strike.nx,
                        ny: strike.ny,
                        pressure: strike.pressure,
                        releasedAt: null,
                        second: nextSecond,
                    })
                    nextSecond = !nextSecond
                }
                const held = new Set<string>()
                for (const hold of frame.holds) {
                    held.add(hold.id)
                    const emitter = live(hold.id)
                    if (emitter) {
                        emitter.nx = hold.nx
                        emitter.ny = hold.ny
                        emitter.pressure = hold.pressure
                    } else if (!full()) {
                        // A hold that was already down when the effect
                        // started, or one that waited for a free slot.
                        emitters.push({
                            born: time,
                            id: hold.id,
                            nx: hold.nx,
                            ny: hold.ny,
                            pressure: hold.pressure,
                            releasedAt: null,
                            second: nextSecond,
                        })
                        nextSecond = !nextSecond
                    }
                }
                // Anything no longer held stops emitting, whether it lifted,
                // was cancelled, or its release never arrived.
                for (const emitter of emitters) {
                    if (!held.has(emitter.id)) release(emitter)
                }

                // A train is gone once its tail has outrun the reach.
                for (let i = emitters.length - 1; i >= 0; i--) {
                    const { releasedAt } = emitters[i]
                    if (releasedAt !== null && speed * (time - releasedAt) > reach) emitters.splice(i, 1)
                }
                // Over the limit, the oldest detached trains go first.
                while (emitters.length > MAX_EMITTERS) {
                    const detached = emitters.findIndex((emitter) => emitter.releasedAt !== null)
                    emitters.splice(detached === -1 ? 0 : detached, 1)
                }

                packed.fill(0)
                amps.fill(0)
                for (let i = 0; i < emitters.length; i++) {
                    const emitter = emitters[i]
                    packed[i * 4] = emitter.nx * aspect
                    packed[i * 4 + 1] = emitter.ny
                    packed[i * 4 + 2] = speed * Math.max(0, time - emitter.born)
                    packed[i * 4 + 3] = emitter.releasedAt === null ? 0 : speed * Math.max(0, time - emitter.releasedAt)
                    amps[i] = PEAK_AMP * (0.72 + 0.28 * emitter.pressure) * (emitter.second ? -1 : 1)
                }
                if (emittersLocation) gl.uniform4fv(emittersLocation, packed)
                if (ampsLocation) gl.uniform1fv(ampsLocation, amps)

                const tones = paletteTones(controls.palette as string)
                const a = toneAt(tones, toneStep)
                const b = secondTone(tones, toneStep)
                ctx.setUniform('uEmitterCount', emitters.length)
                ctx.setUniform('uWaveNumber', (Math.PI * 2) / Math.max(1e-3, wavelength))
                ctx.setUniform('uCarry', reach)
                ctx.setUniform('uToneA', [a[0] * brightness, a[1] * brightness, a[2] * brightness])
                ctx.setUniform('uToneB', [b[0] * brightness, b[1] * brightness, b[2] * brightness])
            }
        })(),
        input: true,
        presets: [
            {
                controls: { brightness: 85, palette: 'SilkCircuit', reach: 50, wavelength: 16, waveSpeed: 5 },
                description: 'Electric purple rings against cyan rings, dark wherever they cross. The house look.',
                name: 'SilkCircuit',
            },
            {
                controls: { brightness: 90, palette: 'Cyberpunk', reach: 30, wavelength: 11, waveSpeed: 8 },
                description: 'Tight, fast magenta rings that cross into dense moire. Made for drumming on pads.',
                name: 'Static',
            },
            {
                controls: { brightness: 85, palette: 'Ice', reach: 90, wavelength: 30, waveSpeed: 3 },
                description: 'Wide, slow swells that roll across the whole rig.',
                name: 'Tide',
            },
            {
                controls: { brightness: 100, palette: MASK_PALETTE, reach: 60, wavelength: 18, waveSpeed: 5 },
                description:
                    'White bands. Put it over another layer with Multiply or Luma Reveal blending and the layer beneath shows only through the bands.',
                name: 'Mask',
            },
        ],
        setup: (ctx) => {
            ctx.registerUniform('uEmitterCount', 0)
            ctx.registerUniform('uWaveNumber', 40)
            ctx.registerUniform('uCarry', 1)
            ctx.registerUniform('uToneA', [1, 0, 1])
            ctx.registerUniform('uToneB', [0, 1, 1])
        },
    },
)
