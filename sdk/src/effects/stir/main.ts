import type { DrawFn } from 'hypercolor'
import { canvas, combo, getInputData, num } from 'hypercolor'

import type { Listen } from '../_shared/contacts'
import { createContacts, LISTEN_CHOICES, LISTEN_TOOLTIP } from '../_shared/contacts'
import type { StirSettings } from './stirring'
import { createStirring } from './stirring'

const PALETTES = ['SilkCircuit', 'Aurora', 'Cyberpunk', 'Vaporwave', 'Ocean', 'Ice', 'Fire', 'Sunset']

export default canvas(
    'Stir',
    {
        palette: combo('Palette', PALETTES, {
            default: 'SilkCircuit',
            group: 'Color',
            tooltip:
                'Dye colors. Each new press takes the next hue from the palette, and colors mix where the currents meet. Device buttons step through it.',
        }),
        swirl: num('Swirl', [0, 100], 55, {
            group: 'Flow',
            step: 1,
            tooltip: 'How hard the smoke curls, and how long currents keep turning after you let go.',
        }),
        linger: num('Linger', [10, 100], 50, {
            group: 'Flow',
            step: 1,
            tooltip: 'How long dye hangs in the tank before it clears.',
        }),
        strength: num('Stir Strength', [10, 100], 60, {
            group: 'Touch',
            step: 1,
            tooltip: 'How much dye and push each press adds. Harder touches make it denser and wider.',
        }),
        bloom: num('Bloom', [0, 100], 50, {
            group: 'Touch',
            step: 1,
            tooltip: 'How far a held key, a still finger, or a quick tap puffs its plume outward.',
        }),
        ambience: num('Ambience', [0, 60], 12, {
            group: 'Ambience',
            step: 1,
            tooltip:
                'Breathing glow while the tank is clear. Set it to 0 to layer Stir over another effect with Screen or Add blending, where clear water leaves the layer beneath untouched.',
        }),
        listen: combo('Listen To', [...LISTEN_CHOICES], {
            default: 'Everything',
            group: 'Input',
            tooltip: LISTEN_TOOLTIP,
        }),
        brightness: num('Brightness', [10, 100], 80, {
            group: 'Ambience',
            step: 1,
            tooltip: 'Master output ceiling.',
        }),
    },
    () => {
        const contacts = createContacts()
        const stirring = createStirring()
        const settings: StirSettings = {
            ambience: 0,
            bloom: 0,
            brightness: 1,
            linger: 0.5,
            palette: 'SilkCircuit',
            strength: 0.6,
            swirl: 0.55,
        }
        let surface: HTMLCanvasElement | null = null
        let surfaceCtx: CanvasRenderingContext2D | null = null
        let image: ImageData | null = null

        const draw: DrawFn = (ctx, time, controls) => {
            const W = ctx.canvas.width
            const H = ctx.canvas.height
            // num() controls arrive as raw authoring values.
            settings.palette = controls.palette as string
            settings.swirl = (controls.swirl as number) / 100
            settings.linger = (controls.linger as number) / 100
            settings.strength = (controls.strength as number) / 100
            settings.bloom = (controls.bloom as number) / 100
            settings.ambience = (controls.ambience as number) / 60
            settings.brightness = (controls.brightness as number) / 100

            // The shaded tank lands in a canvas one pixel per cell, rebuilt
            // only when the grid changes shape.
            const tank = stirring.fit(W, H)
            if (!surface || surface.width !== tank.width || surface.height !== tank.height) {
                surface = document.createElement('canvas')
                surface.width = tank.width
                surface.height = tank.height
                surfaceCtx = surface.getContext('2d')
                image = surfaceCtx ? surfaceCtx.createImageData(tank.width, tank.height) : null
            }

            stirring.advance(time, contacts.read(getInputData(), time, W, H, controls.listen as Listen), settings)

            // ── Draw. Clear water stays pure black, so with Ambience at 0 a
            // Screen or Add layer leaves the effect beneath untouched. ──
            ctx.globalCompositeOperation = 'source-over'
            ctx.fillStyle = '#000'
            ctx.fillRect(0, 0, W, H)

            const { ambience } = stirring
            if (ambience.alpha > 0) {
                ctx.fillStyle = `rgba(${ambience.r},${ambience.g},${ambience.b},${ambience.alpha.toFixed(3)})`
                ctx.fillRect(0, 0, W, H)
            }

            if (surfaceCtx && image && stirring.shade(image.data) > 0) {
                surfaceCtx.putImageData(image, 0, 0)
                // Upscaling the coarse grid with smoothing lets dye glide
                // between LEDs instead of stepping cell to cell.
                ctx.imageSmoothingEnabled = true
                ctx.imageSmoothingQuality = 'high'
                ctx.drawImage(surface, 0, 0, W, H)
            }
        }
        return draw
    },
    {
        input: true,
        category: 'interactive',
        description:
            'Your rig becomes a tank of water you stir with every press. Drag a finger or a held mouse button across it to push swirling smoke through every LED, tap a pad, click, or type to puff a plume of dye from that spot, and mix colors where the currents meet. Pressure thickens the dye and device buttons step the palette. With Ambience at 0, clear water stays dark, so Stir layers over another effect with Screen or Add blending.',
        presets: [
            {
                controls: {
                    palette: 'SilkCircuit',
                    swirl: 55,
                    linger: 50,
                    strength: 60,
                    bloom: 50,
                    ambience: 12,
                    brightness: 80,
                },
                description: 'SilkCircuit purple, teal, pink, and gold curling through a dark tank. The house look.',
                name: 'SilkCircuit',
            },
            {
                controls: {
                    palette: 'Ocean',
                    swirl: 30,
                    linger: 85,
                    strength: 45,
                    bloom: 75,
                    ambience: 16,
                    brightness: 70,
                },
                description: 'Slow, heavy ink that blooms from every press and hangs in the water.',
                name: 'Ink Drop',
            },
            {
                controls: {
                    palette: 'Cyberpunk',
                    swirl: 85,
                    linger: 35,
                    strength: 80,
                    bloom: 40,
                    ambience: 6,
                    brightness: 90,
                },
                description: 'Fast magenta and cyan curls that snap and clear, for drumming on pads.',
                name: 'Neon Smoke',
            },
            {
                controls: {
                    palette: 'SilkCircuit',
                    swirl: 55,
                    linger: 50,
                    strength: 60,
                    bloom: 50,
                    ambience: 0,
                    brightness: 80,
                },
                description:
                    'No ambient glow, so clear water stays dark and a Screen or Add layer leaves the effect beneath untouched until you stir.',
                name: 'Overlay',
            },
        ],
    },
)
