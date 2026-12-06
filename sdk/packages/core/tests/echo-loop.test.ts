import { describe, expect, test } from 'bun:test'

import type { ContactFrame, ContactKind, Hold, Strike } from '../../../src/effects/_shared/contacts'
import type { BeatSource, LoopClock } from '../../../src/effects/echo-loop/loop'
import {
    clearHits,
    createHitPool,
    createLoopClock,
    DROPOUT_GRACE_S,
    findLiveHit,
    GHOST_LEVEL,
    ghostGain,
    hitAge,
    hitPass,
    isBeatTrustworthy,
    loopBeatsFor,
    loopPosition,
    MAX_DT,
    octaveFactor,
    playContacts,
    pruneHits,
    recordHit,
    releaseHit,
    replayHold,
    resizeLoop,
    stepLoopClock,
    updateHeld,
} from '../../../src/effects/echo-loop/loop'

const FRAME = 1 / 60

/** A synthetic engine beat: a steady tempo whose phase runs from `offset` beats. */
function steadyBeat(bpm: number, offset = 0): { source: BeatSource; advance: (dt: number) => void } {
    let beats = offset
    const source: BeatSource = { beatConfidence: 0.85, beatPhase: offset % 1, levelLinear: 0.4, tempo: bpm }
    return {
        advance(dt: number) {
            beats += (dt * bpm) / 60
            source.beatPhase = beats - Math.floor(beats)
        },
        source,
    }
}

/** Phase distance between the clock's beat grid and the engine's, in beats. */
function phaseError(clock: LoopClock, source: BeatSource): number {
    const local = clock.beats - Math.floor(clock.beats)
    const error = source.beatPhase - local
    return Math.abs(error - Math.round(error))
}

function run(clock: LoopClock, seconds: number, fallbackBpm: number, beat: ReturnType<typeof steadyBeat> | null): void {
    const frames = Math.round(seconds / FRAME)
    for (let i = 0; i < frames; i++) {
        beat?.advance(FRAME)
        stepLoopClock(clock, FRAME, fallbackBpm, beat?.source ?? null)
    }
}

describe('echo loop clock', () => {
    test('wraps the loop at a whole number of bars in fixed mode', () => {
        const clock = createLoopClock(120)
        const loopBeats = loopBeatsFor(2)
        expect(loopBeats).toBe(8)
        run(clock, 3.9, 120, null)
        expect(loopPosition(clock, loopBeats)).toBeCloseTo(7.8, 1)
        run(clock, 0.2, 120, null)
        // 4.1 seconds at 120 BPM is 8.2 beats, just past the wrap.
        expect(loopPosition(clock, loopBeats)).toBeCloseTo(0.2, 1)
    })

    test('glides to a new fixed tempo instead of jumping', () => {
        const clock = createLoopClock(120)
        stepLoopClock(clock, FRAME, 90, null)
        expect(clock.bpm).toBeLessThan(120)
        expect(clock.bpm).toBeGreaterThan(110)
        run(clock, 3, 90, null)
        expect(clock.bpm).toBeCloseTo(90, 0)
    })

    test('clamps a stalled frame so the loop cannot leap ahead', () => {
        const clock = createLoopClock(120)
        stepLoopClock(clock, 5, 120, null)
        expect(clock.beats).toBeCloseTo((MAX_DT * 120) / 60, 6)
        stepLoopClock(clock, -1, 120, null)
        expect(clock.beats).toBeCloseTo((MAX_DT * 120) / 60, 6)
    })

    test('keeps time at the slowest render tier, where frames run late as often as early', () => {
        const clock = createLoopClock(120)
        let elapsed = 0
        for (let frame = 0; elapsed < 30 - 1e-9; frame++) {
            const dt = frame % 2 === 0 ? 0.09 : 0.11
            stepLoopClock(clock, dt, 120, null)
            elapsed += dt
        }
        expect(clock.beats).toBeCloseTo(60, 3)
    })

    test('locks tempo and phase onto a steady audio beat', () => {
        const clock = createLoopClock(120)
        const beat = steadyBeat(100, 0.4)
        run(clock, 12, 120, beat)
        expect(clock.locked).toBeTrue()
        expect(clock.bpm).toBeCloseTo(100, 0)
        expect(phaseError(clock, beat.source)).toBeLessThan(0.03)
    })

    test('never runs the clock backward while pulling phase', () => {
        const clock = createLoopClock(60)
        const beat = steadyBeat(60, 0.5)
        let previous = clock.beats
        for (let t = 0; t < 8; t += FRAME) {
            beat.advance(FRAME)
            stepLoopClock(clock, FRAME, 60, beat.source)
            expect(clock.beats).toBeGreaterThan(previous)
            previous = clock.beats
        }
    })

    test('ignores a single off-grid phase reset from a syncopated kick', () => {
        const clock = createLoopClock(120)
        const beat = steadyBeat(120)
        run(clock, 10, 120, beat)
        const settled = phaseError(clock, beat.source)
        // The engine re-anchors its phase on any detected kick, so one on the
        // off-beat shifts its phase by half a beat until the next downbeat.
        for (let t = 0; t < 0.5; t += FRAME) {
            beat.advance(FRAME)
            const shifted = { ...beat.source, beatPhase: (beat.source.beatPhase + 0.5) % 1 }
            stepLoopClock(clock, FRAME, 120, shifted)
        }
        expect(phaseError(clock, beat.source)).toBeLessThan(settled + 0.02)
    })

    test('holds the learned tempo through a short dropout, then falls back', () => {
        const clock = createLoopClock(120)
        const beat = steadyBeat(96)
        run(clock, 10, 120, beat)
        expect(clock.bpm).toBeCloseTo(96, 0)

        const silent: BeatSource = { beatConfidence: 0, beatPhase: 0, levelLinear: 0, tempo: 120 }
        for (let t = 0; t < DROPOUT_GRACE_S - 0.5; t += FRAME) stepLoopClock(clock, FRAME, 120, silent)
        expect(clock.locked).toBeFalse()
        expect(clock.bpm).toBeCloseTo(96, 0)

        for (let t = 0; t < 12; t += FRAME) stepLoopClock(clock, FRAME, 120, silent)
        expect(clock.bpm).toBeCloseTo(120, 0)
    })

    test('falls back to the BPM control when audio never locks', () => {
        const clock = createLoopClock(120)
        const weak: BeatSource = { beatConfidence: 0.2, beatPhase: 0.3, levelLinear: 0.5, tempo: 140 }
        for (let t = 0; t < 3; t += FRAME) stepLoopClock(clock, FRAME, 100, weak)
        expect(clock.locked).toBeFalse()
        expect(clock.bpm).toBeCloseTo(100, 0)
    })

    test('reads a tempo an octave away as the same grid', () => {
        expect(octaveFactor(170, 85)).toBe(2)
        expect(octaveFactor(85, 170)).toBe(0.5)
        expect(octaveFactor(128, 120)).toBe(1)
        expect(octaveFactor(140, 120)).toBe(1)

        const clock = createLoopClock(120)
        run(clock, 10, 120, steadyBeat(85))
        run(clock, 6, 120, steadyBeat(170))
        expect(clock.bpm).toBeCloseTo(85, 0)
    })

    test('keeps its grid when the engine flips to half tempo on the off beat', () => {
        const locked = createLoopClock(170)
        const free = createLoopClock(170)
        run(locked, 10, 170, steadyBeat(170))
        run(free, 10, 170, null)
        const offset = locked.beats - free.beats
        // The engine re-reads the track at 85 BPM, anchored on the clock's
        // odd beats: same grid, so the clock must not slide a beat to match.
        const half = steadyBeat(85, (locked.beats + 1) / 2)
        run(locked, 12, 170, half)
        run(free, 12, 170, null)
        expect(locked.bpm).toBeCloseTo(170, 0)
        expect(Math.abs(locked.beats - free.beats - offset)).toBeLessThan(0.05)
    })

    test('trusts a beat only with confidence and signal', () => {
        const solid: BeatSource = { beatConfidence: 0.7, beatPhase: 0.1, levelLinear: 0.3, tempo: 120 }
        expect(isBeatTrustworthy(solid, false)).toBeTrue()
        expect(isBeatTrustworthy({ ...solid, levelLinear: 0 }, false)).toBeFalse()
        expect(isBeatTrustworthy({ ...solid, beatConfidence: 0 }, false)).toBeFalse()
        expect(isBeatTrustworthy({ ...solid, beatPhase: Number.NaN }, false)).toBeFalse()
        // Hysteresis: a held lock survives a dip that would not acquire one.
        expect(isBeatTrustworthy({ ...solid, beatConfidence: 0.45 }, false)).toBeFalse()
        expect(isBeatTrustworthy({ ...solid, beatConfidence: 0.45 }, true)).toBeTrue()
    })
})

describe('echo loop recorder', () => {
    const loopBeats = 8

    test('replays a hit once per pass with decaying echoes', () => {
        const pool = createHitPool(4)
        const hit = recordHit(pool, 1.5, 0.2, 0.8, 0.6, 0.3, 'pad:0', loopBeats, 0.5)
        expect(hit).not.toBeNull()
        if (!hit) return
        releaseHit(hit, 1.6, true, loopBeats)

        expect(hitPass(hit, 3, loopBeats)).toBe(0)
        expect(hitPass(hit, 9.5, loopBeats)).toBe(1)
        expect(hitAge(hit, 9.75, loopBeats)).toBeCloseTo(0.25, 6)
        expect(hitPass(hit, 17.5, loopBeats)).toBe(2)

        expect(ghostGain(0, 0.5)).toBe(1)
        expect(ghostGain(1, 0.5)).toBeCloseTo(GHOST_LEVEL, 6)
        expect(ghostGain(2, 0.5)).toBeCloseTo(GHOST_LEVEL * 0.5, 6)
        // At zero feedback a hit still echoes exactly once.
        expect(ghostGain(1, 0)).toBeCloseTo(GHOST_LEVEL, 6)
        expect(ghostGain(2, 0)).toBe(0)
    })

    test('records a hold and ends it with or without a lift', () => {
        const pool = createHitPool(4)
        const lifted = recordHit(pool, 0, 0.5, 0.5, 0.2, 0, 'pad:1', loopBeats, 0.75)
        const cancelled = recordHit(pool, 0, 0.1, 0.1, 0.2, 0, 'pad:2', loopBeats, 0.75)
        if (!lifted || !cancelled) throw new Error('pool should have room')

        updateHeld(lifted, 1.5, 0.7, 0.4, 0.9)
        expect(lifted.hold).toBeCloseTo(1.5, 6)
        expect(lifted.pressure).toBeCloseTo(0.9, 6)
        expect(lifted.x1).toBeCloseTo(0.7, 6)
        expect(findLiveHit(pool, 'pad:1')).toBe(lifted)

        releaseHit(lifted, 2, true, loopBeats)
        releaseHit(cancelled, 2, false, loopBeats)
        expect(lifted.live).toBeFalse()
        expect(lifted.lift).toBeTrue()
        expect(lifted.hold).toBeCloseTo(2, 6)
        expect(cancelled.lift).toBeFalse()
        expect(findLiveHit(pool, 'pad:1')).toBeNull()

        // A hold never covers the whole loop, so its glow ends before it relands.
        const long = recordHit(pool, 0, 0.5, 0.5, 0.5, 0, 'pad:3', loopBeats, 0.75)
        if (!long) throw new Error('pool should have room')
        releaseHit(long, 20, true, loopBeats)
        expect(replayHold(long, loopBeats)).toBeLessThan(loopBeats)
    })

    test('a hold longer than the loop still echoes from its release', () => {
        const pool = createHitPool(2)
        const hit = recordHit(pool, 0, 0.5, 0.5, 1, 0, 'pad:0', loopBeats, 0)
        if (!hit) throw new Error('pool should have room')
        releaseHit(hit, 20, true, loopBeats)

        // Released on the third loop: that pass carries the release, and the
        // first replay after it is the hit's one echo at feedback 0.
        expect(hit.at).toBe(0)
        expect(hit.liftAt).toBe(20)
        expect(hitPass(hit, 20, loopBeats)).toBe(0)
        expect(hitAge(hit, 20, loopBeats)).toBeCloseTo(4, 6)
        pruneHits(pool, 20, loopBeats, 0)
        expect(pool.count).toBe(1)
        expect(hitPass(hit, 24.5, loopBeats)).toBe(1)
        expect(ghostGain(hitPass(hit, 24.5, loopBeats), 0)).toBeCloseTo(GHOST_LEVEL, 6)
        pruneHits(pool, 32.5, loopBeats, 0)
        expect(pool.count).toBe(0)
    })

    test('a held hit ages from its landing, not from the loop wrap', () => {
        const pool = createHitPool(1)
        const hit = recordHit(pool, 2, 0.5, 0.5, 1, 0, 'pad:0', loopBeats, 0.5)
        if (!hit) throw new Error('pool should have room')
        // Still held past a wrap: no replay, so no fresh landing flash.
        expect(hitPass(hit, 13, loopBeats)).toBe(0)
        expect(hitAge(hit, 13, loopBeats)).toBeCloseTo(11, 6)
    })

    test('changing the loop length keeps every echo at its pass', () => {
        const pool = createHitPool(2)
        const hit = recordHit(pool, 3, 0.5, 0.5, 1, 0, 'pad:0', 16, 0.5)
        if (!hit) throw new Error('pool should have room')
        releaseHit(hit, 3.1, true, 16)
        const beats = 2 * 16 + 5
        expect(hitPass(hit, beats, 16)).toBe(2)

        resizeLoop(pool, beats, 16, 4)
        expect(hitPass(hit, beats, 4)).toBe(2)
        // It replays at the same offset within the new, shorter loop.
        expect(hit.at % 4).toBeCloseTo(3, 6)
        pruneHits(pool, beats, 4, 0.5)
        expect(pool.count).toBe(1)

        resizeLoop(pool, beats, 4, 16)
        expect(hitPass(hit, beats, 16)).toBe(2)
    })

    test('a pattern shrunk and grown back lands where it was played', () => {
        const pool = createHitPool(8)
        const offsets = [1, 5, 9, 13]
        for (const [contact, offset] of offsets.entries()) {
            const hit = recordHit(pool, offset, 0.5, 0.5, 1, 0, `pad:${contact}`, 16, 0.75)
            if (!hit) throw new Error('pool should have room')
            releaseHit(hit, offset + 3, true, 16)
        }
        let beats = 2 * 16 + 0.5
        // Each hit is on its first echo here.
        const passes = pool.hits.slice(0, pool.count).map((hit) => hitPass(hit, beats, 16))

        resizeLoop(pool, beats, 16, 4)
        beats += 2
        resizeLoop(pool, beats, 4, 16)

        const replayed = pool.hits.slice(0, pool.count)
        expect(replayed.map((hit) => hit.at % 16)).toEqual(offsets)
        // Every hit sat at offset 1 of the short loop and replayed once at
        // beat 33 while it ran, so each is exactly one echo further on.
        expect(replayed.map((hit) => hitPass(hit, beats, 16))).toEqual(passes.map((pass) => pass + 1))
        // Holds come back whole once the loop is long enough again.
        expect(replayed.map((hit) => replayHold(hit, 16))).toEqual([3, 3, 3, 3])
        expect(replayed.map((hit) => replayHold(hit, 4))).toEqual([3, 3, 3, 3])
    })

    test('prunes echoes that decayed below visibility', () => {
        const pool = createHitPool(4)
        const hit = recordHit(pool, 0, 0.5, 0.5, 1, 0, 'pad:0', loopBeats, 0.5)
        if (!hit) throw new Error('pool should have room')
        releaseHit(hit, 0.1, true, loopBeats)

        pruneHits(pool, loopBeats * 2 + 0.5, loopBeats, 0.5)
        expect(pool.count).toBe(1)
        // 0.72 * 0.5^(n - 1) falls under the prune level by the sixth pass.
        pruneHits(pool, loopBeats * 6 + 0.5, loopBeats, 0.5)
        expect(pool.count).toBe(0)
    })

    test('keeps held hits however long they last', () => {
        const pool = createHitPool(2)
        recordHit(pool, 0, 0.5, 0.5, 1, 0, 'pad:0', loopBeats, 0)
        pruneHits(pool, loopBeats * 50, loopBeats, 0)
        expect(pool.count).toBe(1)
    })

    test('a full loop evicts its faintest hit first', () => {
        const pool = createHitPool(3)
        const feedback = 0.5
        const old = recordHit(pool, 0, 0.1, 0.1, 1, 0, 'pad:0', loopBeats, feedback)
        const mid = recordHit(pool, 8, 0.2, 0.2, 1, 0, 'pad:1', loopBeats, feedback)
        const fresh = recordHit(pool, 16, 0.3, 0.3, 1, 0, 'pad:2', loopBeats, feedback)
        if (!old || !mid || !fresh) throw new Error('pool should have room')
        for (const hit of [old, mid, fresh]) releaseHit(hit, hit.at + 0.1, true, loopBeats)

        // At beat 17 the oldest hit is on its second echo, the faintest of the three.
        const next = recordHit(pool, 17, 0.9, 0.9, 1, 0, 'pad:3', loopBeats, feedback)
        expect(next).toBe(old)
        expect(pool.count).toBe(3)
        expect(next?.x0).toBeCloseTo(0.9, 6)
        expect(next?.live).toBeTrue()
    })

    test('drops a landing only when every slot is held', () => {
        const pool = createHitPool(1)
        recordHit(pool, 0, 0.5, 0.5, 1, 0, 'pad:0', loopBeats, 0.5)
        expect(recordHit(pool, 1, 0.5, 0.5, 1, 0, 'pad:1', loopBeats, 0.5)).toBeNull()
    })

    test('clearing erases the loop but keeps fingers that are still down', () => {
        const pool = createHitPool(4)
        const gone = recordHit(pool, 0, 0.1, 0.1, 1, 0, 'pad:0', loopBeats, 0.5)
        const held = recordHit(pool, 1, 0.2, 0.2, 1, 0, 'pad:1', loopBeats, 0.5)
        if (!gone || !held) throw new Error('pool should have room')
        releaseHit(gone, 0.5, true, loopBeats)

        clearHits(pool)
        expect(pool.count).toBe(1)
        expect(pool.hits[0]).toBe(held)
        expect(pool.hits.length).toBe(4)
    })
})

describe('echo loop presses', () => {
    const loopBeats = 8
    const tint = (nx: number, ny: number): number => nx * 0.35 + ny * 0.15

    function press(id: string, nx: number, ny = 0.5, kind: ContactKind = 'touch', pressure = 0.8): Strike {
        return { id, kind, nx, ny, pressure, x: nx * 640, y: ny * 480 }
    }

    function held(strike: Strike, since = 0): Hold {
        return { ...strike, since }
    }

    function frame(
        parts: Partial<Pick<ContactFrame, 'holds' | 'lifts' | 'strikes'>>,
    ): Pick<ContactFrame, 'holds' | 'lifts' | 'strikes'> {
        return { holds: [], lifts: [], strikes: [], ...parts }
    }

    test('a tap that lands and lifts inside one frame records one released hit', () => {
        const pool = createHitPool(4)
        const tap = press('touch:pad:3', 0.3, 0.6)
        playContacts(pool, frame({ lifts: [tap], strikes: [tap] }), 2, loopBeats, 0.75, 1, tint)
        expect(pool.count).toBe(1)
        const hit = pool.hits[0]
        expect(hit.live).toBeFalse()
        expect(hit.lift).toBeTrue()
        expect(hit.at).toBe(2)
        expect(hit.hue).toBeCloseTo(tint(0.3, 0.6), 6)
    })

    test('a held key records its hold and lifts with a release ring', () => {
        const pool = createHitPool(4)
        const key = press('key:KeyF', 0.4, 0.5, 'key', 1)
        playContacts(pool, frame({ holds: [held(key)], strikes: [key] }), 0, loopBeats, 0.75, 1, tint)
        playContacts(pool, frame({ holds: [held(key)] }), 0.5, loopBeats, 0.75, 2, tint)
        playContacts(pool, frame({ holds: [held(key)] }), 1, loopBeats, 0.75, 3, tint)
        expect(findLiveHit(pool, 'key:KeyF')?.hold).toBeCloseTo(1, 6)
        playContacts(pool, frame({ lifts: [key] }), 1.5, loopBeats, 0.75, 4, tint)
        expect(pool.count).toBe(1)
        expect(pool.hits[0].live).toBeFalse()
        expect(pool.hits[0].lift).toBeTrue()
        expect(pool.hits[0].hold).toBeCloseTo(1.5, 6)
        expect(pool.hits[0].pressure).toBe(1)
    })

    test('a mouse drag follows the cursor and lifts where it let go', () => {
        const pool = createHitPool(4)
        playContacts(
            pool,
            frame({ holds: [held(press('pointer', 0.2), 0)], strikes: [press('pointer', 0.2)] }),
            0,
            loopBeats,
            0.75,
            1,
            tint,
        )
        playContacts(pool, frame({ holds: [held(press('pointer', 0.4), 0)] }), 0.25, loopBeats, 0.75, 2, tint)
        playContacts(pool, frame({ holds: [held(press('pointer', 0.6), 0)] }), 0.5, loopBeats, 0.75, 3, tint)
        playContacts(pool, frame({ lifts: [press('pointer', 0.6)] }), 0.75, loopBeats, 0.75, 4, tint)
        const hit = pool.hits[0]
        expect(pool.count).toBe(1)
        expect(hit.x0).toBeCloseTo(0.2, 6)
        expect(hit.x1).toBeCloseTo(0.6, 6)
        expect(hit.lift).toBeTrue()
    })

    test('a press that lifts and lands again inside one frame plays twice', () => {
        const pool = createHitPool(4)
        const key = press('key:KeyL', 0.7, 0.4, 'key', 1)
        playContacts(
            pool,
            frame({ holds: [held(key)], lifts: [key], strikes: [key, key] }),
            3,
            loopBeats,
            0.75,
            1,
            tint,
        )
        expect(pool.count).toBe(2)
        const live = pool.hits.slice(0, pool.count).filter((hit) => hit.live)
        const done = pool.hits.slice(0, pool.count).filter((hit) => !hit.live)
        expect(live).toHaveLength(1)
        expect(done).toHaveLength(1)
        expect(done[0].lift).toBeTrue()
        playContacts(pool, frame({ holds: [held(key)] }), 3.5, loopBeats, 0.75, 2, tint)
        expect(pool.count).toBe(2)
        expect(findLiveHit(pool, 'key:KeyL')).toBe(live[0])
    })

    test('a landing on a press still down ends it without a ring when no lift came between', () => {
        const pool = createHitPool(4)
        const click = press('pointer', 0.5)
        playContacts(pool, frame({ holds: [held(click)], strikes: [click] }), 0, loopBeats, 0.75, 1, tint)
        playContacts(pool, frame({ holds: [held(click)], strikes: [click] }), 1, loopBeats, 0.75, 2, tint)
        expect(pool.count).toBe(2)
        expect(pool.hits[0].live).toBeFalse()
        expect(pool.hits[0].lift).toBeFalse()
        expect(pool.hits[1].live).toBeTrue()
    })

    test('a press that vanishes without a lift lets go quietly', () => {
        const pool = createHitPool(4)
        const finger = press('touch:pad:1', 0.5)
        playContacts(pool, frame({ holds: [held(finger)], strikes: [finger] }), 0, loopBeats, 0.75, 1, tint)
        playContacts(pool, frame({}), 0.5, loopBeats, 0.75, 2, tint)
        expect(pool.hits[0].live).toBeFalse()
        expect(pool.hits[0].lift).toBeFalse()
    })

    test('a press already down when the page loads records on sight', () => {
        const pool = createHitPool(4)
        playContacts(pool, frame({ holds: [held(press('touch:pad:2', 0.1, 0.9))] }), 4, loopBeats, 0.75, 1, tint)
        expect(pool.count).toBe(1)
        expect(pool.hits[0].live).toBeTrue()
        expect(pool.hits[0].at).toBe(4)
    })
})
