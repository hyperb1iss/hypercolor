import { afterEach, beforeEach, describe, expect, test } from 'bun:test'

import { createLineFit } from '../../../src/faces/shared/typography'

/** A line `ems` wide at whatever size it is set in, and how often it was measured. */
function line(ems: number, fontSize: number) {
    const state = { ems, fontSize, hidden: false, measured: 0 }
    const element = {
        get offsetWidth() {
            state.measured += 1
            return state.hidden ? 0 : state.ems * state.fontSize
        },
        state,
    }
    return { element: element as unknown as HTMLElement, state }
}

const globals = globalThis as Record<string, unknown>
let original: unknown

beforeEach(() => {
    original = globals.getComputedStyle
    globals.getComputedStyle = (element: { state: { fontSize: number } }) => ({
        fontSize: `${element.state.fontSize}px`,
    })
})

afterEach(() => {
    globals.getComputedStyle = original
})

describe('createLineFit', () => {
    test('a line with room keeps the size asked for', () => {
        const fit = createLineFit(line(2.4, 150).element)
        expect(fit(150, 400, 'Rajdhani', 0)).toBe(150)
    })

    test('a wider font shrinks until the line fills its room', () => {
        const { element, state } = line(3.8, 150)
        const fit = createLineFit(element)
        const size = fit(150, 380, 'Orbitron', 0)
        expect(size).toBeCloseTo(100)
        // Measured at the size it was given, it asks for the same again.
        state.fontSize = size
        expect(fit(150, 380, 'Orbitron', 5)).toBeCloseTo(100)
    })

    test('a change of font is measured at once, and a late font within a second', () => {
        const { element, state } = line(2, 100)
        const fit = createLineFit(element)
        expect(fit(100, 200, 'Bebas Neue', 0)).toBe(100)
        state.ems = 4
        expect(fit(100, 200, 'Bebas Neue', 0.5)).toBe(100)
        expect(state.measured).toBe(1)
        expect(fit(100, 200, 'Bebas Neue', 1)).toBe(50)
        state.ems = 2.5
        expect(fit(100, 200, 'Exo 2', 1.1)).toBe(80)
    })

    test('a hidden line keeps its last measure and is measured when it shows', () => {
        const { element, state } = line(4, 100)
        state.hidden = true
        const fit = createLineFit(element)
        expect(fit(100, 200, 'Orbitron', 0)).toBe(100)
        state.hidden = false
        expect(fit(100, 200, 'Orbitron', 0.1)).toBe(50)
    })
})
