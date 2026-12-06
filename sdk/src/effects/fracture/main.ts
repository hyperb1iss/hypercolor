import type { DrawFn } from 'hypercolor'
import { canvas, combo, getInputData, num } from 'hypercolor'

import type { Listen } from '../_shared/contacts'
import { createContacts, LISTEN_CHOICES, LISTEN_TOOLTIP } from '../_shared/contacts'
import type { Tone } from '../_shared/tones'
import { OVERLAY_PALETTES, paletteTones, toneAt, toneCss } from '../_shared/tones'
import type { Shard } from './shatter'
import { shatter } from './shatter'

/** One crack: the shards a single press broke loose. */
interface Crack {
    /** Contact that made it, while that contact is still down. */
    contact: string | null
    born: number
    /** When the press let go. Shards hold until then, and die after it. */
    releasedAt: number | null
    shards: Shard[]
    tones: [Tone, Tone]
    scatter: number
    /** Every shard has gone out. */
    spent: boolean
}

const MAX_CRACKS = 28
/** Seconds between one ring lighting and the next: the speed of the crack. */
const RING_STAGGER_S = 0.028
/** A shard lands at full strength, then settles to its resting level. */
const IMPACT_FLASH_S = 0.07
/** A pause this long between strikes ends a run, and the next run takes the next pair of tones. */
const PHRASE_GAP_S = 0.35
/** The longest a run keeps one pair, so nonstop typing still moves through the palette. */
const RUN_LENGTH = 16

function easeOutCubic(t: number): number {
    const inv = 1 - Math.max(0, Math.min(1, t))
    return 1 - inv * inv * inv
}

export default canvas(
    'Fracture',
    {
        palette: combo('Palette', [...OVERLAY_PALETTES], {
            default: 'SilkCircuit',
            group: 'Color',
            tooltip:
                'Shard colors. Each run of strikes takes the next two colors in the palette, and device buttons shift where it starts. White turns the shards into windows for a Multiply or Luma Reveal layer.',
        }),
        reach: num('Reach', [15, 100], 40, {
            group: 'Shape',
            step: 1,
            tooltip: 'How far each crack runs from the strike. Lighter touches crack a smaller area.',
        }),
        shards: num('Shards', [3, 14], 7, {
            group: 'Shape',
            step: 1,
            tooltip:
                'How many pieces each strike breaks into. Fewer pieces are bigger and bolder, which reads better on a keyboard or a pad grid.',
        }),
        linger: num('Linger', [5, 100], 30, {
            group: 'Motion',
            step: 1,
            tooltip: 'How long shards stay lit after you let go.',
        }),
        scatter: num('Scatter', [0, 100], 55, {
            group: 'Motion',
            step: 1,
            tooltip: 'How far shards fly apart as they go out.',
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
    () => {
        const contacts = createContacts()
        const cracks: Crack[] = []
        const lastTrail = new Map<string, { x: number; y: number }>()
        let pair = -1
        let run = 0
        let lastStrike = Number.NEGATIVE_INFINITY
        let phase = 0
        let seed = 0x51c1

        const draw: DrawFn = (ctx, time, controls) => {
            const W = ctx.canvas.width
            const H = ctx.canvas.height
            const minSide = Math.min(W, H)
            // num() controls arrive as raw authoring values.
            const tones = paletteTones(controls.palette as string)
            const reach = Math.hypot(W, H) * (0.06 + ((controls.reach as number) / 100) * 0.4)
            const rays = Math.round(controls.shards as number)
            const life = 0.15 + ((controls.linger as number) / 100) * 1.8
            const scatter = ((controls.scatter as number) / 100) * minSide * 0.22
            const brightness = (controls.brightness as number) / 100

            const crack = (x: number, y: number, size: number, contact: string | null): void => {
                seed = (seed + 0x9e3779b9) >>> 0
                cracks.push({
                    born: time,
                    contact,
                    releasedAt: contact === null ? time : null,
                    scatter,
                    spent: false,
                    shards: shatter(x, y, {
                        fill: 0.58,
                        rays,
                        reach: reach * size,
                        rings: Math.max(2, Math.round(rays * 0.4)),
                        seam: minSide * 0.011,
                        seed,
                    }),
                    tones: [toneAt(tones, phase + pair), toneAt(tones, phase + pair + 1)],
                })
                while (cracks.length > MAX_CRACKS) cracks.shift()
            }

            const frame = contacts.read(getInputData(), time, W, H, controls.listen as Listen)
            phase += frame.buttonPresses

            for (const strike of frame.strikes) {
                // One run of strikes shares a pair of tones, so fast playing
                // reads as two colors and not a walk through the palette.
                if (time - lastStrike > PHRASE_GAP_S || run >= RUN_LENGTH) {
                    pair++
                    run = 0
                }
                run++
                lastStrike = time
                // A contact that lifted and landed again inside one frame
                // lets go of its earlier crack.
                for (const entry of cracks) {
                    if (entry.contact === strike.id) {
                        entry.contact = null
                        entry.releasedAt ??= time
                    }
                }
                crack(strike.x, strike.y, 0.55 + strike.pressure * 0.45, strike.id)
                lastTrail.set(strike.id, { x: strike.x, y: strike.y })
            }

            // A finger or a held pointer dragged across the surface leaves a
            // trail of smaller cracks behind it.
            const held = new Set<string>()
            for (const hold of frame.holds) {
                held.add(hold.id)
                if (hold.kind === 'key') continue
                const last = lastTrail.get(hold.id)
                if (!last) {
                    lastTrail.set(hold.id, { x: hold.x, y: hold.y })
                } else if (Math.hypot(hold.x - last.x, hold.y - last.y) > reach * 0.42) {
                    crack(hold.x, hold.y, 0.5 + hold.pressure * 0.2, null)
                    lastTrail.set(hold.id, { x: hold.x, y: hold.y })
                }
            }
            for (const id of lastTrail.keys()) {
                if (!held.has(id)) lastTrail.delete(id)
            }

            // Shards hold while their press is down and start dying on release.
            for (const entry of cracks) {
                if (entry.releasedAt === null && (entry.contact === null || !held.has(entry.contact))) {
                    entry.releasedAt = time
                }
            }

            // ── Draw: oldest crack first, so a new strike lands on top. ──
            ctx.globalCompositeOperation = 'source-over'
            ctx.fillStyle = '#000'
            ctx.fillRect(0, 0, W, H)
            for (const entry of cracks) {
                entry.spent = entry.releasedAt !== null
                for (const shard of entry.shards) {
                    const ignite = entry.born + shard.ring * RING_STAGGER_S
                    if (time < ignite) {
                        entry.spent = false
                        continue
                    }
                    const shardLife = life * (0.35 + shard.roll * 0.9)
                    const dying =
                        entry.releasedAt === null ? 0 : (time - Math.max(ignite, entry.releasedAt)) / shardLife
                    if (dying >= 1) continue
                    entry.spent = false

                    // Level: a full-strength impact, then a resting level that
                    // falls off toward the edge of the crack.
                    const rest = 0.95 - shard.depth * 0.2
                    const impact = Math.max(0, 1 - (time - ignite) / IMPACT_FLASH_S)
                    const level = (rest + (1 - rest) * impact) * brightness

                    // Dying shards slide outward, turn a little, and shrink
                    // to nothing at full strength. A shard never dims: a
                    // faded flat color is a muddy one on LEDs.
                    const fly = easeOutCubic(dying)
                    const ox = shard.dx * entry.scatter * fly * (0.5 + shard.depth)
                    const oy = shard.dy * entry.scatter * fly * (0.5 + shard.depth)
                    const turn = (shard.roll - 0.5) * 0.6 * fly
                    const scale = dying < 0.4 ? 1 : 1 - ((dying - 0.4) / 0.6) ** 2
                    const cos = Math.cos(turn) * scale
                    const sin = Math.sin(turn) * scale

                    ctx.fillStyle = toneCss(entry.tones[shard.tone], level)
                    ctx.beginPath()
                    for (let i = 0; i < shard.points.length; i++) {
                        const px = shard.points[i].x - shard.cx
                        const py = shard.points[i].y - shard.cy
                        const x = shard.cx + ox + px * cos - py * sin
                        const y = shard.cy + oy + px * sin + py * cos
                        if (i === 0) ctx.moveTo(x, y)
                        else ctx.lineTo(x, y)
                    }
                    ctx.closePath()
                    ctx.fill()
                }
            }
            for (let index = cracks.length - 1; index >= 0; index--) {
                if (cracks[index].spent) cracks.splice(index, 1)
            }
        }
        return draw
    },
    {
        input: true,
        category: 'interactive',
        description:
            'Every key press, tap, and click cracks a burst of flat glass shards out from where it landed. Hold to keep them lit, let go and they fly apart, drag to leave a trail of breaks. It is dark between strikes, so it layers over any other effect.',
        presets: [
            {
                controls: { palette: 'SilkCircuit', reach: 40, shards: 7, linger: 30, scatter: 55, brightness: 85 },
                description: 'Purple, teal, and pink shards that snap out and scatter. The house look.',
                name: 'SilkCircuit',
            },
            {
                controls: { palette: 'Ice', reach: 90, shards: 13, linger: 85, scatter: 20, brightness: 80 },
                description: 'Wide cracks of many small panes that hang in place like a stained window.',
                name: 'Cathedral',
            },
            {
                controls: { palette: 'Cyberpunk', reach: 40, shards: 6, linger: 10, scatter: 100, brightness: 95 },
                description: 'A few big pieces that flash and are gone, for fast typing and drumming.',
                name: 'Staccato',
            },
            {
                controls: { palette: 'White', reach: 70, shards: 8, linger: 60, scatter: 35, brightness: 100 },
                description:
                    'White shards. Set this layer to Multiply or Luma Reveal and the layer beneath shows only through the breaks.',
                name: 'Mask',
            },
        ],
    },
)
