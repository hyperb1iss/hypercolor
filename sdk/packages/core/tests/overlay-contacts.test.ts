import { describe, expect, test } from 'bun:test'

import { createContacts, keyPoint } from '../../../src/effects/_shared/contacts'
import { MASK_PALETTE, paletteTones, toneAt, toneCss } from '../../../src/effects/_shared/tones'
import type { InputData, KeyInputEvent, MouseInputEvent, TouchContact, TouchInputEvent } from '../src/input'

const W = 640
const H = 480
let sequence = 0

function idle(): InputData {
    return {
        declared: true,
        degraded: false,
        deviceButtons: { buttons: {}, events: [], held: [] },
        dropped: 0,
        fresh: true,
        healthy: true,
        keyboard: { events: [], keys: {}, recent: [] },
        mouse: {
            available: false,
            buttons: {},
            down: false,
            events: [],
            mode: 'none',
            nx: 0,
            ny: 0,
            scroll: { line120X: 0, line120Y: 0, pixelX: 0, pixelY: 0 },
            velocity: 0,
            x: 0,
            y: 0,
        },
        routed: true,
        touch: { down: false, events: [], touches: [] },
    }
}

function key(name: string, state: KeyInputEvent['state']): KeyInputEvent {
    sequence += 1
    return { atMs: 0, key: name, kind: 'key', repeatCount: 1, seq: sequence, source: 'kbd0', state }
}

function finger(contact: number, nx: number, ny: number, pressure = 0.5): TouchContact {
    return { canvas: { nx, ny, x: nx * W, y: ny * H }, contact, device: 'pad', pressure, x: nx, y: ny }
}

function touch(contact: TouchContact, phase: TouchInputEvent['phase']): TouchInputEvent {
    sequence += 1
    return { ...contact, atMs: 0, kind: 'touch', phase, repeatCount: 1, seq: sequence, source: 'pad' }
}

function click(state: 'pressed' | 'released'): MouseInputEvent {
    sequence += 1
    return { atMs: 0, button: 'left', kind: 'button', repeatCount: 1, seq: sequence, source: 'mouse0', state }
}

describe('overlay contacts', () => {
    test('a key press strikes once, holds until release, then lifts at the same point', () => {
        const contacts = createContacts()
        const input = idle()
        input.keyboard = { events: [key('f', 'pressed')], keys: { f: true }, recent: ['f'] }
        const down = contacts.read(input, 1, W, H)
        expect(down.strikes).toHaveLength(1)
        expect(down.holds).toHaveLength(1)
        expect(down.holds[0].since).toBe(1)

        input.keyboard = { events: [key('f', 'repeated')], keys: { f: true }, recent: [] }
        const repeat = contacts.read(input, 1.5, W, H)
        expect(repeat.strikes).toHaveLength(0)
        expect(repeat.holds[0].since).toBe(1)

        input.keyboard = { events: [key('f', 'released')], keys: {}, recent: [] }
        const up = contacts.read(input, 2, W, H)
        expect(up.holds).toHaveLength(0)
        expect(up.lifts).toHaveLength(1)
        expect(up.lifts[0].x).toBe(down.strikes[0].x)
        expect(up.lifts[0].id).toBe(down.strikes[0].id)
    })

    test('the same events seen twice strike once', () => {
        const contacts = createContacts()
        const input = idle()
        input.keyboard = { events: [key('a', 'pressed')], keys: { a: true }, recent: ['a'] }
        expect(contacts.read(input, 1, W, H).strikes).toHaveLength(1)
        expect(contacts.read(input, 1, W, H).strikes).toHaveLength(0)
    })

    test('a key whose release was dropped lets go once the keyboard is empty', () => {
        const contacts = createContacts()
        const input = idle()
        input.keyboard = { events: [key('a', 'pressed')], keys: { a: true }, recent: ['a'] }
        contacts.read(input, 1, W, H)
        input.keyboard = { events: [], keys: {}, recent: [] }
        expect(contacts.read(input, 2, W, H).holds).toHaveLength(0)
    })

    test('a finger strikes where it lands and its hold follows it', () => {
        const contacts = createContacts()
        const input = idle()
        const landed = finger(3, 0.25, 0.5, 0.8)
        input.touch = { down: true, events: [touch(landed, 'began')], touches: [landed] }
        const down = contacts.read(input, 1, W, H)
        expect(down.strikes[0]).toMatchObject({ kind: 'touch', nx: 0.25, ny: 0.5, pressure: 0.8, x: 160, y: 240 })

        const moved = finger(3, 0.75, 0.5, 0.4)
        input.touch = { down: true, events: [], touches: [moved] }
        const drag = contacts.read(input, 1.2, W, H)
        expect(drag.strikes).toHaveLength(0)
        expect(drag.holds[0]).toMatchObject({ id: down.strikes[0].id, nx: 0.75, pressure: 0.4, since: 1 })

        input.touch = { down: false, events: [touch(moved, 'ended')], touches: [] }
        const up = contacts.read(input, 1.4, W, H)
        expect(up.holds).toHaveLength(0)
        expect(up.lifts[0].nx).toBe(0.75)
    })

    test('a touch on a surface with no place in this canvas is ignored', () => {
        const contacts = createContacts()
        const input = idle()
        const offCanvas = { ...finger(1, 0.5, 0.5), canvas: null }
        input.touch = { down: true, events: [touch(offCanvas, 'began')], touches: [offCanvas] }
        const frame = contacts.read(input, 1, W, H)
        expect(frame.strikes).toHaveLength(0)
        expect(frame.holds).toHaveLength(0)
    })

    test('a click strikes at the cursor and the held button drags its hold', () => {
        const contacts = createContacts()
        const input = idle()
        input.mouse = {
            ...input.mouse,
            available: true,
            down: true,
            events: [click('pressed')],
            mode: 'absolute',
            nx: 0.5,
            ny: 0.25,
        }
        const down = contacts.read(input, 1, W, H)
        expect(down.strikes[0]).toMatchObject({ kind: 'pointer', x: 320, y: 120 })
        expect(down.holds).toHaveLength(1)

        input.mouse = { ...input.mouse, events: [], nx: 0.75 }
        expect(contacts.read(input, 1.1, W, H).holds[0].nx).toBe(0.75)

        input.mouse = { ...input.mouse, down: false, events: [click('released')] }
        const up = contacts.read(input, 1.2, W, H)
        expect(up.holds).toHaveLength(0)
        expect(up.lifts[0].nx).toBe(0.75)
    })

    test('a click with no pointer position strikes nothing', () => {
        const contacts = createContacts()
        const input = idle()
        input.mouse = { ...input.mouse, down: true, events: [click('pressed')] }
        expect(contacts.read(input, 1, W, H).strikes).toHaveLength(0)
    })

    test('a keyboard that delivers keys as touches silences the plain key stream', () => {
        const contacts = createContacts()
        const input = idle()
        const escapeKey = finger(0, 0.02, 0.1, 1)
        input.keyboard = { events: [key('Escape', 'pressed')], keys: { Escape: true }, recent: ['Escape'] }
        input.touch = {
            down: true,
            events: [{ ...touch(escapeKey, 'began'), physicalCode: 'evdev:key:1' }],
            touches: [escapeKey],
        }
        const down = contacts.read(input, 1, W, H)
        expect(down.strikes).toHaveLength(1)
        expect(down.strikes[0]).toMatchObject({ kind: 'touch', nx: 0.02, ny: 0.1 })
        expect(down.holds).toHaveLength(1)

        input.keyboard = { events: [key('Escape', 'released'), key('a', 'pressed')], keys: { a: true }, recent: ['a'] }
        input.touch = { down: false, events: [], touches: [] }
        const next = contacts.read(input, 1.1, W, H)
        expect(next.strikes).toHaveLength(0)
        expect(next.holds).toHaveLength(0)
    })

    test('a key touch on another device still silences the key stream', () => {
        const contacts = createContacts()
        const input = idle()
        const elsewhere: TouchContact = { canvas: null, contact: 30, device: 'kbd', pressure: 1, x: 0.3, y: 0.5 }
        input.keyboard = { events: [key('a', 'pressed')], keys: { a: true }, recent: ['a'] }
        input.touch = {
            down: true,
            events: [{ ...touch(elsewhere, 'began'), physicalCode: 'evdev:key:30' }],
            touches: [elsewhere],
        }
        const frame = contacts.read(input, 1, W, H)
        expect(frame.strikes).toHaveLength(0)
        expect(frame.holds).toHaveLength(0)
    })

    test('Touch hears only touches, and Keys and Mouse hears only the host', () => {
        const pad = finger(1, 0.5, 0.5)
        const mixed = (): InputData => {
            const input = idle()
            input.keyboard = { events: [key('a', 'pressed')], keys: { a: true }, recent: ['a'] }
            input.touch = { down: true, events: [touch(pad, 'began')], touches: [pad] }
            input.mouse = {
                ...input.mouse,
                available: true,
                down: true,
                events: [click('pressed')],
                mode: 'absolute',
                nx: 0.2,
                ny: 0.2,
            }
            return input
        }
        const kinds = (listen?: 'Everything' | 'Touch' | 'Keys and Mouse') => {
            const frame = createContacts().read(mixed(), 1, W, H, listen)
            expect(frame.holds.map((hold) => hold.kind).sort()).toEqual(frame.strikes.map((s) => s.kind).sort())
            return frame.strikes.map((strike) => strike.kind).sort()
        }
        expect(kinds()).toEqual(['key', 'pointer', 'touch'])
        expect(kinds('Touch')).toEqual(['touch'])
        expect(kinds('Keys and Mouse')).toEqual(['key', 'pointer'])
    })

    test('a release with no physical code still ends the hold its press began', () => {
        const contacts = createContacts()
        const input = idle()
        input.keyboard = {
            events: [{ ...key('a', 'pressed'), physicalCode: 'evdev:key:30' }, key('s', 'pressed')],
            keys: { a: true, s: true },
            recent: ['a', 's'],
        }
        expect(contacts.read(input, 1, W, H).holds).toHaveLength(2)

        input.keyboard = { events: [key('a', 'released')], keys: { s: true }, recent: [] }
        const frame = contacts.read(input, 1.1, W, H)
        expect(frame.lifts).toHaveLength(1)
        expect(frame.holds.map((hold) => hold.id)).toEqual(['key:s'])
    })

    test('a touch that ends and begins again inside one frame restarts its hold', () => {
        const contacts = createContacts()
        const input = idle()
        const pad = finger(4, 0.5, 0.5)
        input.touch = { down: true, events: [touch(pad, 'began')], touches: [pad] }
        expect(contacts.read(input, 1, W, H).holds[0].since).toBe(1)

        input.touch = { down: true, events: [touch(pad, 'ended'), touch(pad, 'began')], touches: [pad] }
        const frame = contacts.read(input, 2, W, H)
        expect(frame.lifts).toHaveLength(1)
        expect(frame.strikes).toHaveLength(1)
        expect(frame.holds[0].since).toBe(2)
    })

    test('a click that ends and starts again inside one frame lifts and restarts its hold', () => {
        const contacts = createContacts()
        const input = idle()
        input.mouse = {
            ...input.mouse,
            available: true,
            down: true,
            events: [click('pressed')],
            mode: 'absolute',
            nx: 0.5,
            ny: 0.5,
        }
        expect(contacts.read(input, 1, W, H).holds[0].since).toBe(1)

        input.mouse = { ...input.mouse, events: [click('released'), click('pressed')] }
        const frame = contacts.read(input, 2, W, H)
        expect(frame.lifts).toHaveLength(1)
        expect(frame.strikes).toHaveLength(1)
        expect(frame.holds[0].since).toBe(2)
    })

    test('every key has a stable point inside the canvas', () => {
        for (const name of ['a', 'KeyQ', '/', 'Space', 'Enter', 'ArrowUp', 'F11', 'ShiftLeft']) {
            const point = keyPoint(name)
            expect(point).toEqual(keyPoint(name))
            expect(point.nx).toBeGreaterThan(0)
            expect(point.nx).toBeLessThan(1)
            expect(point.ny).toBeGreaterThan(0)
            expect(point.ny).toBeLessThan(1)
        }
        expect(keyPoint('Enter')).not.toEqual(keyPoint('ArrowUp'))
        expect(keyPoint('q').nx).toBeLessThan(keyPoint('p').nx)
        expect(keyPoint('1').ny).toBeLessThan(keyPoint('z').ny)
    })
})

describe('overlay tones', () => {
    test('tones are saturated palette stops with no near-black entries', () => {
        for (const palette of ['SilkCircuit', 'Fire', 'Ice', 'Cyberpunk']) {
            const tones = paletteTones(palette)
            expect(tones.length).toBeGreaterThanOrEqual(2)
            for (const tone of tones) {
                expect(Math.max(...tone)).toBeCloseTo(1, 5)
                expect(Math.min(...tone)).toBeLessThan(0.3)
            }
        }
    })

    test('the mask palette is pure white and tones wrap in both directions', () => {
        expect(paletteTones(MASK_PALETTE)).toEqual([[1, 1, 1]])
        const tones = paletteTones('SilkCircuit')
        expect(toneAt(tones, tones.length)).toBe(tones[0])
        expect(toneAt(tones, -1)).toBe(tones[tones.length - 1])
        expect(toneAt(tones, 1.9)).toBe(tones[1])
        expect(toneCss([1, 0, 0.5], 0.5, 2)).toBe('rgba(128,0,64,1.000)')
    })
})
