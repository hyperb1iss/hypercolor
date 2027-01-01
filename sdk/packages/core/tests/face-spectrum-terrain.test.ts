import { describe, expect, test } from 'bun:test'

import { terrainHeight } from '../../../src/faces/spectrum/terrain'

const POINTS = 48

/** Every height along the terrain with all 24 bands at `level`. */
function flat(level: number): number[] {
    const mel = new Float32Array(24).fill(level)
    return Array.from({ length: POINTS }, (_, index) => terrainHeight(mel, index, POINTS))
}

describe('spectrum terrain', () => {
    test('silence lies flat and a full band reaches the top', () => {
        expect(Math.max(...flat(0))).toBe(0)
        expect(Math.min(...flat(1))).toBe(1)
        expect(terrainHeight([], 0, POINTS)).toBe(0)
    })

    test('music at a normal loudness stands clear of the baseline', () => {
        // The average tallest, middle and lowest of the 24 bands the engine
        // sends for a 120 bpm mix at -12 dBFS RMS.
        expect(flat(0.212)[0]).toBeGreaterThan(0.35)
        expect(flat(0.062)[0]).toBeGreaterThan(0.15)
        expect(flat(0.039)[0]).toBeGreaterThan(0.1)
    })

    test('louder music always stands taller', () => {
        // What the tallest band of that mix exceeds in one frame of ten, at
        // -30, -24, -18, -12 and -8 dBFS RMS.
        const heights = [0.075, 0.149, 0.307, 0.613, 0.846].map((level) => flat(level)[0] ?? 0)
        for (let index = 1; index < heights.length; index += 1) {
            expect(heights[index]).toBeGreaterThan((heights[index - 1] ?? 0) + 0.08)
        }
        expect(heights.at(-1)).toBeLessThan(0.95)
    })

    test('bands keep their place from low to high', () => {
        const mel = new Float32Array(24)
        mel[0] = 0.5
        mel[23] = 0.2
        expect(terrainHeight(mel, 0, POINTS)).toBeGreaterThan(terrainHeight(mel, POINTS - 1, POINTS))
        expect(terrainHeight(mel, POINTS - 1, POINTS)).toBeGreaterThan(0)
        expect(terrainHeight(mel, POINTS / 2, POINTS)).toBe(0)
    })
})
