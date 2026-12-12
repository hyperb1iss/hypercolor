import { describe, expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

/**
 * The effect page is a thin shell over the stirring instrument, whose overlay
 * behavior has its own headless tests. What stays here is the one thing only
 * the shell can break: painting anything over clear water.
 */
describe('stir overlay contract', () => {
    const main = readFileSync(resolve(import.meta.dirname, '../../../src/effects/stir/main.ts'), 'utf8')

    test('fills black every frame, then washes only behind the ambience guard', () => {
        const black = main.indexOf("ctx.fillStyle = '#000'")
        const guard = main.indexOf('if (ambience.alpha > 0) {')
        const fills = [...main.matchAll(/fillRect\(/g)].map((match) => match.index)
        expect(main).not.toContain('clearRect(')
        expect(black).toBeGreaterThan(0)
        expect(guard).toBeGreaterThan(black)
        expect(fills).toHaveLength(2)
        expect(fills[0]).toBeGreaterThan(black)
        expect(fills[0]).toBeLessThan(guard)
        expect(fills[1]).toBeGreaterThan(guard)
    })

    test('draws the dye only when some cell is visible', () => {
        const draws = [...main.matchAll(/drawImage\(/g)].map((match) => match.index)
        const guard = main.indexOf('stirring.shade(image.data) > 0')
        expect(draws).toHaveLength(1)
        expect(guard).toBeGreaterThan(0)
        expect(draws[0]).toBeGreaterThan(guard)
    })
})
