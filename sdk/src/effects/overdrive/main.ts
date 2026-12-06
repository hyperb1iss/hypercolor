import type { DrawFn } from 'hypercolor'
import { canvas, combo, getInputData, getPalette, num } from 'hypercolor'

import type { Listen } from '../_shared/contacts'
import { createContacts, LISTEN_CHOICES, LISTEN_TOOLTIP } from '../_shared/contacts'
import type { Tone } from '../_shared/tones'
import { MASK_PALETTE, OVERLAY_PALETTES, paletteTones, toneAt, toneCss } from '../_shared/tones'
import type { StreamSettings } from './stream'
import { createStream, ECHO_OFFSET, ECHO_SLIDE_S, ECHO_WIDTH, REST_WIDTH } from './stream'

const DIRECTIONS = ['Right', 'Left', 'Up', 'Down', 'Outward', 'Inward']

/** Stream speed with no tempo, in track lengths per second. */
const DRIFT = 0.3
/** Speed added at full charge with Boost at 100, in track lengths per second. */
const BOOST_MAX = 2.6
/** A fresh mark lands a little brighter than it travels. */
const PUNCH = 0.12
const PUNCH_S = 0.14

interface StreamColors {
    /** One flat colour per cruising run, in palette order. */
    tones: Tone[]
    /**
     * The overdrive pair: the palette's accent and the next tone that clearly
     * differs from it, or the one that differs most in a close-knit palette.
     */
    hot: Tone
    hotEcho: Tone
}

function streamColors(name: string): StreamColors {
    const tones = paletteTones(name)
    const accent = getPalette(name)?.accent
    let nearest = 0
    if (accent) {
        const value = Number.parseInt(accent.replace('#', ''), 16)
        const rgb = [((value >> 16) & 255) / 255, ((value >> 8) & 255) / 255, (value & 255) / 255]
        const off = (tone: Tone): number =>
            Math.abs(tone[0] - rgb[0]) + Math.abs(tone[1] - rgb[1]) + Math.abs(tone[2] - rgb[2])
        for (let i = 1; i < tones.length; i++) {
            if (off(tones[i]) < off(tones[nearest])) nearest = i
        }
    }
    const hot = tones[nearest]
    const apart = (tone: Tone): number =>
        Math.abs(tone[0] - hot[0]) + Math.abs(tone[1] - hot[1]) + Math.abs(tone[2] - hot[2])
    let hotEcho = hot
    for (let i = 1; i < tones.length; i++) {
        const tone = toneAt(tones, nearest + i)
        if (apart(tone) > apart(hotEcho)) hotEcho = tone
        if (apart(tone) >= 0.9) break
    }
    return { hot, hotEcho, tones }
}

/**
 * A chevron band across the whole cross axis, apex leading. `front` and
 * `back` are the band's edges along the track in [0, 1]; `depth` is how far
 * the wings trail the apex, in the same units.
 */
function fillChevron(
    ctx: CanvasRenderingContext2D,
    width: number,
    height: number,
    direction: string,
    front: number,
    back: number,
    depth: number,
): void {
    if (front <= 0 || back - depth >= 1) return
    const horizontal = direction === 'Right' || direction === 'Left'
    const reversed = direction === 'Left' || direction === 'Up'
    const length = horizontal ? width : height
    const cross = horizontal ? height : width
    const point = (along: number, across: number): [number, number] => {
        const a = reversed ? length - along * length : along * length
        return horizontal ? [a, across] : [across, a]
    }
    const outline = [
        point(front - depth, 0),
        point(front, cross / 2),
        point(front - depth, cross),
        point(back - depth, cross),
        point(back, cross / 2),
        point(back - depth, 0),
    ]
    ctx.beginPath()
    ctx.moveTo(outline[0][0], outline[0][1])
    for (let i = 1; i < outline.length; i++) ctx.lineTo(outline[i][0], outline[i][1])
    ctx.closePath()
    ctx.fill()
}

/**
 * One loop of a frame outline around the canvas centre. `taper` morphs it
 * from a square (0) through an octagon to a diamond (1).
 */
function traceFrame(
    ctx: CanvasRenderingContext2D,
    width: number,
    height: number,
    radius: number,
    taper: number,
    clockwise: boolean,
): void {
    const cx = width / 2
    const cy = height / 2
    const r = radius
    const q = radius / (1 + taper)
    const ring: [number, number][] = [
        [r, 0],
        [q, q],
        [0, r],
        [-q, q],
        [-r, 0],
        [-q, -q],
        [0, -r],
        [q, -q],
    ]
    if (!clockwise) ring.reverse()
    ctx.moveTo(cx + ring[0][0] * cx, cy + ring[0][1] * cy)
    for (let i = 1; i < ring.length; i++) ctx.lineTo(cx + ring[i][0] * cx, cy + ring[i][1] * cy)
    ctx.closePath()
}

/** A frame band between two radii, the inner loop wound backwards to cut the hole. */
function fillFrame(
    ctx: CanvasRenderingContext2D,
    width: number,
    height: number,
    outer: number,
    inner: number,
    taper: number,
): void {
    if (outer <= 0) return
    ctx.beginPath()
    traceFrame(ctx, width, height, outer, taper, true)
    if (inner > 0) traceFrame(ctx, width, height, inner, taper, false)
    ctx.fill()
}

export default canvas(
    'Overdrive',
    {
        palette: combo('Palette', [...OVERLAY_PALETTES], {
            default: 'SilkCircuit',
            group: 'Color',
            tooltip:
                'Each chevron takes the next colour in the palette. White turns the stream into a mask for Multiply or Luma Reveal blending.',
        }),
        direction: combo('Direction', DIRECTIONS, {
            default: 'Right',
            group: 'Stream',
            tooltip: 'Which way the stream runs. Outward and Inward turn it into a tunnel of nested frames.',
        }),
        boost: num('Boost', [0, 100], 65, {
            group: 'Stream',
            step: 1,
            tooltip: 'How hard tempo accelerates the stream. At 0 it only ever drifts.',
        }),
        sustain: num('Sustain', [10, 100], 45, {
            group: 'Stream',
            step: 1,
            tooltip: 'How long momentum holds after you stop. High values coast; low values drop the moment you pause.',
        }),
        size: num('Size', [50, 300], 100, {
            group: 'Shape',
            step: 5,
            tooltip:
                'How thick each chevron is. Turn it up on a keyboard or a pad grid, where a thin band falls between the lights.',
        }),
        sharpness: num('Sharpness', [0, 100], 55, {
            group: 'Shape',
            step: 1,
            tooltip:
                'How pointed the chevrons are, from flat bars to deep arrows. In a tunnel it runs from squares to diamonds.',
        }),
        listen: combo('Listen To', [...LISTEN_CHOICES], {
            default: 'Everything',
            group: 'Input',
            tooltip: LISTEN_TOOLTIP,
        }),
        brightness: num('Brightness', [10, 100], 90, {
            group: 'Shape',
            step: 1,
            tooltip: 'Master output ceiling.',
        }),
    },
    () => {
        const contacts = createContacts()
        const stream = createStream()
        const settings: StreamSettings = { boost: 0, drift: DRIFT, halfLife: 0.6, tail: 0 }
        let colors = streamColors('SilkCircuit')
        let colorsFor = 'SilkCircuit'
        let phase = 0
        let lastTime = 0

        const draw: DrawFn = (ctx, time, controls) => {
            const dt = Math.max(0, Math.min(0.25, time - lastTime))
            lastTime = time
            const W = ctx.canvas.width
            const H = ctx.canvas.height
            // num() controls arrive as raw authoring values.
            const paletteName = controls.palette as string
            const direction = controls.direction as string
            const sharpness = (controls.sharpness as number) / 100
            const brightness = (controls.brightness as number) / 100
            if (paletteName !== colorsFor) {
                colors = streamColors(paletteName)
                colorsFor = paletteName
            }

            const mask = paletteName === MASK_PALETTE
            const tunnel = direction === 'Outward' || direction === 'Inward'
            const horizontal = direction === 'Right' || direction === 'Left'
            // Wing depth as a share of the track, held to the same slope on
            // either axis.
            const depth = tunnel ? 0 : (sharpness * 0.45 * (horizontal ? H : W)) / (horizontal ? W : H)

            settings.boost = ((controls.boost as number) / 100) * BOOST_MAX
            settings.halfLife = 0.25 + (((controls.sustain as number) - 10) / 90) * 1.35
            settings.tail = depth
            settings.width = (REST_WIDTH * (controls.size as number)) / 100

            const frame = contacts.read(getInputData(), time, W, H, controls.listen as Listen)
            // Device buttons step the stream's colours along the palette.
            phase += frame.buttonPresses
            stream.advance(
                {
                    dt,
                    holds: frame.holds,
                    strikes: frame.strikes.map((strike) => strike.pressure),
                    time,
                },
                settings,
            )

            // Every mark is one flat, opaque fill on a cleared frame: nothing
            // glows and nothing is lit between marks.
            ctx.globalCompositeOperation = 'source-over'
            ctx.fillStyle = '#000'
            ctx.fillRect(0, 0, W, H)

            // Outward frames grow until the corners clear; inward ones start
            // just outside the corners' reach so a strike shows at once.
            const outwardReach = 1 + sharpness
            const inwardReach = 1 + sharpness * 0.5
            for (const chevron of stream.chevrons) {
                const half = chevron.width / 2
                if (chevron.s + half <= 0) continue
                // A mask wants every mark at full value; colour gets a small
                // landing flash instead.
                const settle = mask ? 0 : PUNCH * Math.min(1, chevron.age / PUNCH_S)
                const level = brightness * (1 - settle)
                // Cruising marks step through the palette. A mark launched in
                // overdrive drops that for the accent and throws a second band
                // in the accent's opposite, sliding out from behind it.
                const main = chevron.hot ? colors.hot : toneAt(colors.tones, chevron.step + phase)
                const doubled = chevron.hot ? Math.min(1, chevron.age / ECHO_SLIDE_S) : 0
                const echoCentre = chevron.s - chevron.width * ECHO_OFFSET * doubled
                const echoHalf = (chevron.width * ECHO_WIDTH) / 2

                if (tunnel) {
                    const band = (centre: number, halfWidth: number): void => {
                        if (direction === 'Outward') {
                            fillFrame(
                                ctx,
                                W,
                                H,
                                (centre + halfWidth) * outwardReach,
                                (centre - halfWidth) * outwardReach,
                                sharpness,
                            )
                        } else {
                            fillFrame(
                                ctx,
                                W,
                                H,
                                (1 - centre + halfWidth) * inwardReach,
                                (1 - centre - halfWidth) * inwardReach,
                                sharpness,
                            )
                        }
                    }
                    if (doubled > 0) {
                        ctx.fillStyle = toneCss(colors.hotEcho, level)
                        band(echoCentre, echoHalf)
                    }
                    ctx.fillStyle = toneCss(main, level)
                    band(chevron.s, half)
                } else {
                    if (doubled > 0) {
                        ctx.fillStyle = toneCss(colors.hotEcho, level)
                        fillChevron(ctx, W, H, direction, echoCentre + echoHalf, echoCentre - echoHalf, depth)
                    }
                    ctx.fillStyle = toneCss(main, level)
                    fillChevron(ctx, W, H, direction, chevron.s + half, chevron.s - half, depth)
                }
            }
        }
        return draw
    },
    {
        input: true,
        category: 'interactive',
        description:
            'Every key, tap, and click fires a chevron across your rig, and the whole stream runs as fast as you do: type slowly and a few drift by, hammer away and a packed train screams past and doubles up. Stop and it coasts off to black, so it layers cleanly over another effect.',
        presets: [
            {
                controls: {
                    palette: 'SilkCircuit',
                    direction: 'Right',
                    boost: 65,
                    sustain: 45,
                    sharpness: 55,
                    size: 100,
                    brightness: 90,
                },
                description: 'Purple, teal, pink, and gold arrows racing left to right. The house look.',
                name: 'SilkCircuit',
            },
            {
                controls: {
                    palette: 'Cyberpunk',
                    direction: 'Outward',
                    boost: 70,
                    sustain: 50,
                    sharpness: 100,
                    size: 100,
                    brightness: 90,
                },
                description: 'Diamond frames bursting out of the centre, a tunnel that rushes at you as you speed up.',
                name: 'Tunnel',
            },
            {
                controls: {
                    palette: 'Sunset',
                    direction: 'Up',
                    boost: 30,
                    sustain: 100,
                    sharpness: 20,
                    size: 100,
                    brightness: 85,
                },
                description: 'Wide, blunt bars that climb slowly and keep their momentum long after you stop.',
                name: 'Heavy',
            },
            {
                controls: {
                    palette: 'White',
                    direction: 'Right',
                    boost: 65,
                    sustain: 45,
                    sharpness: 55,
                    size: 100,
                    brightness: 100,
                },
                description:
                    'White chevrons for masking. Put it over a layer with Multiply or Luma Reveal blending and the layer beneath shows only through the chevrons.',
                name: 'Mask',
            },
        ],
    },
)
