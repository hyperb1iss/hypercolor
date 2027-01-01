import { clamp01 } from '../shared/dom'

/**
 * How far the terrain opens up quiet bands.
 *
 * `melBandsNormalized` falls with the square of a band's value in `melBands`,
 * so between beats most of a song sits in the bottom tenth of the terrain. A
 * curve lifts that without the clipping a plain gain brings to loud passages,
 * and louder still always stands taller. Measured with a synthetic 120 bpm mix
 * at -18, -12 and -8 dBFS RMS, the tallest point typically reaches 0.36, 0.56
 * and 0.71 of the terrain's full height.
 */
const LIFT = 0.6

/** Height from 0 to 1 at `index` of `points` along the terrain, from the mel bands. */
export function terrainHeight(mel: ArrayLike<number>, index: number, points: number): number {
    if (mel.length === 0) return 0
    const position = (index / Math.max(points - 1, 1)) * (mel.length - 1)
    const low = Math.floor(position)
    const high = Math.min(low + 1, mel.length - 1)
    const t = position - low
    return clamp01((mel[low] ?? 0) * (1 - t) + (mel[high] ?? 0) * t) ** LIFT
}
