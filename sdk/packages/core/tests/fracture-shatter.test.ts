import { describe, expect, test } from 'bun:test'

import { shatter } from '../../../src/effects/fracture/shatter'

const OPTIONS = { fill: 0.6, rays: 8, reach: 200, rings: 3, seam: 4, seed: 7 }

describe('fracture shatter', () => {
    test('one seed always cracks the same way and another cracks differently', () => {
        expect(shatter(320, 240, OPTIONS)).toEqual(shatter(320, 240, OPTIONS))
        expect(shatter(320, 240, { ...OPTIONS, seed: 8 })).not.toEqual(shatter(320, 240, OPTIONS))
    })

    test('shards stay within reach, sit in their ring order, and point away from the strike', () => {
        const shards = shatter(320, 240, OPTIONS)
        expect(shards.length).toBeGreaterThan(8)
        expect(shards.length).toBeLessThanOrEqual(OPTIONS.rays * OPTIONS.rings)
        for (const shard of shards) {
            expect(shard.points.length).toBe(shard.ring === 0 ? 3 : 4)
            expect(Math.hypot(shard.dx, shard.dy)).toBeCloseTo(1, 5)
            expect(shard.depth).toBeGreaterThan(0)
            expect(shard.depth).toBeLessThan(1)
            for (const point of shard.points) {
                // Ring jitter can push a corner a little past the nominal reach.
                expect(Math.hypot(point.x - 320, point.y - 240)).toBeLessThan(OPTIONS.reach * 1.25)
            }
        }
    })

    test('seams keep neighbouring shards apart', () => {
        const tight = shatter(320, 240, { ...OPTIONS, fill: 1, seam: 0.5 })
        const wide = shatter(320, 240, { ...OPTIONS, fill: 1, seam: 8 })
        const area = (shards: ReturnType<typeof shatter>) =>
            shards.reduce((total, shard) => {
                let sum = 0
                for (let i = 0; i < shard.points.length; i++) {
                    const a = shard.points[i]
                    const b = shard.points[(i + 1) % shard.points.length]
                    sum += a.x * b.y - b.x * a.y
                }
                return total + Math.abs(sum) / 2
            }, 0)
        expect(area(wide)).toBeLessThan(area(tight) * 0.9)
    })

    test('a shard too small for its seam is dropped instead of drawn inside out', () => {
        const shards = shatter(320, 240, { ...OPTIONS, fill: 1, reach: 12, seam: 6 })
        for (const shard of shards) {
            for (const point of shard.points) {
                const fromCenter = (point.x - shard.cx) * shard.dx + (point.y - shard.cy) * shard.dy
                expect(Number.isFinite(fromCenter)).toBe(true)
            }
        }
        expect(shards.length).toBeLessThan(OPTIONS.rays * OPTIONS.rings)
    })
})
