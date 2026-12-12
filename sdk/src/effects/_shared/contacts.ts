/**
 * One contact model for every way a person can press on a rig: fingers on a
 * touch surface, keys on a keyboard, and pointer clicks. Input overlays read
 * strikes, holds, and lifts from here instead of handling three event
 * streams each.
 *
 * A keyboard that reports where its keys sit delivers each press as a touch
 * under the key. Those touches carry the key's physical code, and once one
 * arrives the plain keyboard stream is dropped, so no press strikes twice.
 *
 * Everything is stamped on the render clock. Event timestamps only arrive on
 * frames that carry events, so anything timed on them stalls on quiet frames.
 */

import type { InputData } from 'hypercolor'
import { keyToGridPosition } from 'hypercolor'

export type ContactKind = 'touch' | 'key' | 'pointer'

/** A press at a canvas point. */
export interface Strike {
    /** Stable for the life of the press, unique across kinds. */
    id: string
    kind: ContactKind
    /** Canvas x in pixels. */
    x: number
    /** Canvas y in pixels. */
    y: number
    /** Normalized canvas x in [0, 1]. */
    nx: number
    /** Normalized canvas y in [0, 1]. */
    ny: number
    /** Pressure in [0, 1]. Keys and clicks press at full weight. */
    pressure: number
}

/** A press that is still down. Fingers and the pointer move while held. */
export interface Hold extends Strike {
    /** Render-clock time the press landed, in seconds. */
    since: number
}

/** What changed on the rig this frame. */
export interface ContactFrame {
    /** Presses that landed this frame. */
    strikes: Strike[]
    /** Presses that let go this frame, at their last known point. */
    lifts: Strike[]
    /** Presses currently down. */
    holds: Hold[]
    /** Device control buttons pressed this frame. */
    buttonPresses: number
    /** Wheel notches scrolled this frame, signed. */
    scroll: number
}

/** Choices for an overlay's Listen To control. */
export const LISTEN_CHOICES = ['Everything', 'Touch', 'Keys and Mouse'] as const

export type Listen = (typeof LISTEN_CHOICES)[number]

/** Tooltip for an overlay's Listen To control. */
export const LISTEN_TOOLTIP =
    'Which presses play this layer. Touch is fingers on pads, plus keys on keyboards that report where each key sits. Pick Touch for a layer placed on one device, so mouse clicks and typing elsewhere leave it alone.'

export interface Contacts {
    read(input: InputData, time: number, width: number, height: number, listen?: Listen): ContactFrame
}

// A keyboard's character block sits below its function row and left of its
// navigation cluster, so the QWERTY grid is inset to roughly where those
// keys are on a board that fills the canvas.
const KEY_X0 = 0.05
const KEY_X_SPAN = 0.82
const KEY_Y0 = 0.22
const KEY_Y_SPAN = 0.66

function hashUnit(text: string, seed: number): number {
    let hash = 2166136261 ^ seed
    for (let i = 0; i < text.length; i++) {
        hash ^= text.charCodeAt(i)
        hash = Math.imul(hash, 16777619)
    }
    return ((hash >>> 0) % 10007) / 10007
}

/**
 * Approximate normalized canvas point for a key. Characters land on their
 * QWERTY cell; every other key gets a stable point of its own, so Enter and
 * the arrows still strike somewhere and always the same somewhere.
 */
export function keyPoint(key: string, physicalCode?: string): { nx: number; ny: number } {
    const grid = keyToGridPosition(key) ?? (physicalCode ? keyToGridPosition(physicalCode) : null)
    if (grid) return { nx: KEY_X0 + grid.x * KEY_X_SPAN, ny: KEY_Y0 + grid.y * KEY_Y_SPAN }
    const name = physicalCode ?? key
    return { nx: 0.06 + hashUnit(name, 1) * 0.88, ny: 0.1 + hashUnit(name, 2) * 0.8 }
}

function clamp01(value: number): number {
    return Math.max(0, Math.min(1, value))
}

export function createContacts(): Contacts {
    const keyHolds = new Map<string, Hold>()
    const touchSince = new Map<string, number>()
    let pointerHold: Hold | null = null
    let pointerButtons = 0
    // Set once a keyboard delivers its keys as touches under each key. From
    // then on the keyboard stream would only repeat those presses at
    // guessed points.
    let keysArriveAsTouches = false
    let lastTouchSeq = -1
    let lastKeySeq = -1
    let lastMouseSeq = -1
    let lastButtonSeq = -1

    return {
        read(input, time, width, height, listen = 'Everything') {
            const hearsTouch = listen !== 'Keys and Mouse'
            const hearsHost = listen !== 'Touch'
            const strikes: Strike[] = []
            const lifts: Strike[] = []
            const holds: Hold[] = []
            const at = (kind: ContactKind, id: string, nx: number, ny: number, pressure: number): Strike => ({
                id,
                kind,
                nx,
                ny,
                pressure,
                x: nx * width,
                y: ny * height,
            })

            // ── Touch surfaces: exact points, live pressure ──
            let seq = lastTouchSeq
            for (const event of input.touch.events) {
                seq = Math.max(seq, event.seq)
                // A touch that names a key is a key press, wherever it landed.
                if (event.physicalCode) keysArriveAsTouches = true
                if (event.seq <= lastTouchSeq || !hearsTouch || !event.canvas || event.phase === 'cancelled') continue
                const strike = at(
                    'touch',
                    `touch:${event.device}:${event.contact}`,
                    event.canvas.nx,
                    event.canvas.ny,
                    event.pressure,
                )
                if (event.phase === 'began') {
                    strikes.push(strike)
                    // A contact number reused inside one frame is a new press.
                    touchSince.set(strike.id, time)
                } else lifts.push(strike)
            }
            lastTouchSeq = seq

            const liveTouches = new Set<string>()
            for (const touch of input.touch.touches) {
                if (!hearsTouch || !touch.canvas) continue
                const id = `touch:${touch.device}:${touch.contact}`
                liveTouches.add(id)
                let since = touchSince.get(id)
                if (since === undefined) {
                    since = time
                    touchSince.set(id, since)
                }
                holds.push({ ...at('touch', id, touch.canvas.nx, touch.canvas.ny, touch.pressure), since })
            }
            for (const id of touchSince.keys()) {
                if (!liveTouches.has(id)) touchSince.delete(id)
            }

            // ── Keys: approximate points, full weight. Auto-repeat is not a
            // new press. ──
            const hearsKeys = hearsHost && !keysArriveAsTouches
            if (!hearsKeys) keyHolds.clear()
            seq = lastKeySeq
            for (const event of input.keyboard.events) {
                seq = Math.max(seq, event.seq)
                if (event.seq <= lastKeySeq || !hearsKeys) continue
                // Keyed by name: a release the host synthesizes carries no
                // physical code, and it still has to find its press.
                const id = `key:${event.key}`
                if (event.state === 'pressed') {
                    const point = keyPoint(event.key, event.physicalCode)
                    const strike = at('key', id, point.nx, point.ny, 1)
                    strikes.push(strike)
                    keyHolds.set(id, { ...strike, since: time })
                } else if (event.state === 'released') {
                    const held = keyHolds.get(id)
                    if (held) {
                        keyHolds.delete(id)
                        lifts.push(at('key', id, held.nx, held.ny, 1))
                    }
                }
            }
            lastKeySeq = seq
            // A release lost to a dropped event must not leave a key lit
            // forever: with nothing held on the keyboard, nothing is held here.
            if (keyHolds.size > 0 && !Object.values(input.keyboard.keys).some(Boolean)) keyHolds.clear()
            for (const held of keyHolds.values()) {
                holds.push({ ...at('key', held.id, held.nx, held.ny, 1), since: held.since })
            }

            // ── Pointer: a click strikes where the cursor is, and a held
            // button drags its hold along. ──
            const { mouse } = input
            const pointerNx = clamp01(mouse.nx)
            const pointerNy = clamp01(mouse.ny)
            seq = lastMouseSeq
            for (const event of mouse.events) {
                seq = Math.max(seq, event.seq)
                if (event.seq <= lastMouseSeq || event.kind !== 'button') continue
                if (!hearsHost || !mouse.available) continue
                if (event.state === 'pressed') {
                    const strike = at('pointer', 'pointer', pointerNx, pointerNy, 1)
                    strikes.push(strike)
                    if (!pointerHold) pointerHold = { ...strike, since: time }
                    pointerButtons++
                } else if (event.state === 'released') {
                    pointerButtons = Math.max(0, pointerButtons - 1)
                    // A click that ends inside the frame still lifts, so a
                    // press later in the same frame starts a hold of its own.
                    if (pointerButtons === 0 && pointerHold) {
                        lifts.push(at('pointer', 'pointer', pointerHold.nx, pointerHold.ny, 1))
                        pointerHold = null
                    }
                }
            }
            lastMouseSeq = seq
            if (pointerHold) {
                if (hearsHost && mouse.available && mouse.down) {
                    pointerHold = { ...at('pointer', 'pointer', pointerNx, pointerNy, 1), since: pointerHold.since }
                    holds.push(pointerHold)
                } else {
                    lifts.push(at('pointer', 'pointer', pointerHold.nx, pointerHold.ny, 1))
                    pointerHold = null
                    pointerButtons = 0
                }
            }

            // ── Device control buttons ──
            let buttonPresses = 0
            seq = lastButtonSeq
            for (const event of input.deviceButtons.events) {
                seq = Math.max(seq, event.seq)
                if (event.seq <= lastButtonSeq) continue
                if (event.state === 'pressed') buttonPresses++
            }
            lastButtonSeq = seq

            return { buttonPresses, holds, lifts, scroll: mouse.scroll.line120Y / 120, strikes }
        },
    }
}
