/**
 * Flat tones for input overlays: a palette's own stops, taken exactly and
 * pushed to full strength, instead of colors interpolated between them.
 * Blends between two saturated stops pass through grey, and grey on an LED
 * is a dim white.
 */

import { getPalette } from 'hypercolor'

export type Tone = [number, number, number]

/** Palette choices for an overlay, ending with the mask entry. */
export const OVERLAY_PALETTES = [
    'SilkCircuit',
    'Cyberpunk',
    'Vaporwave',
    'Aurora',
    'Ice',
    'Fire',
    'Sunset',
    'Candy',
    'White',
] as const

/** The palette entry that draws pure white, for Multiply and Luma Reveal layers. */
export const MASK_PALETTE = 'White'

const WHITE: Tone = [1, 1, 1]
const cache = new Map<string, Tone[]>()

function parseHex(hex: string): Tone {
    const h = hex.replace('#', '')
    return [
        Number.parseInt(h.slice(0, 2), 16) / 255,
        Number.parseInt(h.slice(2, 4), 16) / 255,
        Number.parseInt(h.slice(4, 6), 16) / 255,
    ]
}

/** Strip most of the white out of a color and lift its peak channel to full. */
function saturateTone([r, g, b]: Tone): Tone {
    const max = Math.max(r, g, b)
    if (max <= 1e-6) return [0, 0, 0]
    const floor = Math.min(r, g, b) * 0.85
    const span = max - floor
    return [(r - floor) / span, (g - floor) / span, (b - floor) / span]
}

/**
 * The flat tones of a palette, brightest-capable stops only. A palette's
 * near-black stops are skipped: an overlay's dark is the layer beneath.
 */
export function paletteTones(name: string): Tone[] {
    const cached = cache.get(name)
    if (cached) return cached
    let tones: Tone[]
    if (name === MASK_PALETTE) {
        tones = [WHITE]
    } else {
        const stops = (getPalette(name)?.stops ?? []).map(parseHex)
        const bright = stops.filter((stop) => Math.max(...stop) >= 0.5)
        tones = (bright.length >= 2 ? bright : stops).map(saturateTone).filter((tone) => Math.max(...tone) > 0)
        if (tones.length === 0) tones = [WHITE]
    }
    cache.set(name, tones)
    return tones
}

/** The tone at `index`, wrapping around the palette in either direction. */
export function toneAt(tones: readonly Tone[], index: number): Tone {
    const count = tones.length
    return tones[((Math.trunc(index) % count) + count) % count]
}

/** CSS color for a tone at `level` brightness and `alpha` coverage. */
export function toneCss(tone: Tone, level: number, alpha = 1): string {
    const gain = Math.max(0, Math.min(1, level)) * 255
    const a = Math.max(0, Math.min(1, alpha))
    return `rgba(${Math.round(tone[0] * gain)},${Math.round(tone[1] * gain)},${Math.round(tone[2] * gain)},${a.toFixed(3)})`
}
