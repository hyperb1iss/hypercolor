/**
 * Loop clock and hit recorder for Echo Loop.
 *
 * Both are plain state machines with no canvas, DOM, or SDK imports, so the
 * beat lock and the recorder run the same under a test as in the daemon.
 * The clock mutates one object and the recorder recycles a fixed pool of
 * hits, so an ordinary frame allocates nothing here.
 */

import type { ContactFrame } from '../_shared/contacts'

export const BEATS_PER_BAR = 4

/** Hits kept in the loop at once. A full pool evicts its faintest hit. */
export const HIT_CAPACITY = 256

/**
 * The loop clock's tempo bounds. The slowest tempo still advances faster
 * than the phase lock can pull backward (`MAX_SLEW`), which keeps the clock
 * monotonic so a replayed hit can never fire twice.
 */
export const MIN_CLOCK_BPM = 30
export const MAX_CLOCK_BPM = 240

/**
 * Longest frame step the clock integrates, so a stall cannot leap the loop.
 * It sits well above the 100 ms frames of the slowest render tier: a cap at
 * the frame period itself would drop time on every late frame and run slow.
 */
export const MAX_DT = 0.25

/**
 * Beat confidence needed to take the clock, and the lower level it must
 * fall under to let go. The gap keeps a tracker hovering near one threshold
 * from flapping between audio and the fallback tempo.
 */
export const ACQUIRE_CONFIDENCE = 0.55
export const RELEASE_CONFIDENCE = 0.35

/** Audio level under which a beat estimate is treated as left over from silence. */
export const SILENCE_LEVEL = 0.02

/**
 * Seconds the clock keeps the learned tempo after the beat source drops
 * out, so a breakdown or a quiet bridge keeps the loop on the old grid
 * instead of sliding to the fallback tempo and back.
 */
export const DROPOUT_GRACE_S = 4

/** Per-second approach rates toward the audio tempo, the fallback after a dropout, and a fixed tempo. */
const AUDIO_TEMPO_RATE = 1.5
const DROPOUT_TEMPO_RATE = 0.6
const FIXED_TEMPO_RATE = 4

/** Share of the phase error corrected per second while locked. */
const PHASE_PULL = 1.5

/** Fastest phase correction, in beats per second, so the playhead never visibly lurches. */
const MAX_SLEW = 0.25

/**
 * Phase errors inside this window (in the engine's beat units) are jitter
 * the lock follows. Larger ones are usually a syncopated kick that reset
 * the engine's phase off the grid, so they are ignored until they persist.
 */
const CAPTURE_WINDOW = 0.2

/** Seconds an out-of-window phase error must persist before the lock follows it. */
const RELOCK_S = 1.5

/** Tempo ratio tolerance for treating an estimate as the same tempo an octave away. */
const OCTAVE_TOLERANCE = 0.12

/** Engine beats per clock beat to try, same tempo first. */
const OCTAVE_FACTORS = [1, 2, 0.5]

/** First echo level, relative to the live hit; feedback scales every later pass. */
export const GHOST_LEVEL = 0.72

/** Ghosts weaker than this are invisible on LEDs and leave the loop. */
export const PRUNE_LEVEL = 0.025

/**
 * A replayed hold stops short of the whole loop, so its glow lets go
 * before the hit lands again. At the fastest tempos on a one-bar loop the
 * release tail can still meet that next landing, whose flash covers it.
 */
const MAX_HOLD_FRACTION = 0.9

/** The beat fields the clock reads from the engine's audio analysis. */
export interface BeatSource {
    /** Consistency of the inter-onset intervals behind `tempo`, 0 to 1. */
    beatConfidence: number
    /** Position within the engine's current beat, 0 on the beat. */
    beatPhase: number
    /** Normalized overall level, 0 to 1. */
    levelLinear: number
    /** Estimated tempo in BPM; the engine reports 120 when it has none. */
    tempo: number
}

export interface LoopClock {
    /** Musical position in beats since the clock started; never decreases. */
    beats: number
    /** Tempo driving the clock right now. */
    bpm: number
    /** Whether the audio beat steered the clock on the last step. */
    locked: boolean
    /** Seconds the phase error has stayed outside the capture window. */
    outlier: number
    /** Seconds since the audio beat last passed the trust check. */
    sinceTrusted: number
}

export function createLoopClock(bpm: number): LoopClock {
    return {
        beats: 0,
        bpm: clampBpm(bpm),
        locked: false,
        outlier: 0,
        sinceTrusted: Number.POSITIVE_INFINITY,
    }
}

function clamp(value: number, min: number, max: number): number {
    return Math.min(max, Math.max(min, value))
}

function clampBpm(bpm: number): number {
    return Number.isFinite(bpm) ? clamp(bpm, MIN_CLOCK_BPM, MAX_CLOCK_BPM) : 120
}

/** Frame-rate independent exponential approach. */
function approach(current: number, target: number, rate: number, dt: number): number {
    return current + (target - current) * (1 - Math.exp(-rate * dt))
}

/**
 * Whether the engine's beat estimate is solid enough to steer the loop.
 * The engine reports confidence 0 under its noise gate and before it has
 * enough onsets for a tempo, so silence and a cold tracker both fail here.
 */
export function isBeatTrustworthy(beat: BeatSource, wasLocked: boolean): boolean {
    if (!Number.isFinite(beat.tempo) || beat.tempo <= 0) return false
    if (!Number.isFinite(beat.beatPhase) || !Number.isFinite(beat.beatConfidence)) return false
    if (!(beat.levelLinear >= SILENCE_LEVEL)) return false
    return beat.beatConfidence >= (wasLocked ? RELEASE_CONFIDENCE : ACQUIRE_CONFIDENCE)
}

/**
 * How many engine beats fit in one clock beat. The engine folds its tempo
 * into 60 to 180 BPM, so the same track can read as 85 or 170 between
 * estimates; following that jump would double or halve the loop and
 * scramble the recorded pattern, so an estimate an octave away from the
 * running tempo is read as the same grid.
 */
export function octaveFactor(engineTempo: number, clockBpm: number): number {
    for (let i = 0; i < OCTAVE_FACTORS.length; i++) {
        const factor = OCTAVE_FACTORS[i]
        if (Math.abs(engineTempo / factor / clockBpm - 1) <= OCTAVE_TOLERANCE) return factor
    }
    return 1
}

/** Wrap a phase difference onto the shorter way around the beat, in [-0.5, 0.5). */
function wrapUnit(value: number): number {
    return value - Math.floor(value + 0.5)
}

/**
 * Advance the clock by `dt` seconds.
 *
 * `beat` is the engine's beat estimate in Audio Beat mode and `null` in
 * Fixed BPM mode. With a trustworthy beat the tempo glides to the engine's
 * and a bounded first-order phase lock pulls the clock's beat grid onto
 * the engine's beat phase. Without one the clock free-runs: at the learned
 * tempo for `DROPOUT_GRACE_S` after a lock, then gliding to `fallbackBpm`.
 */
export function stepLoopClock(clock: LoopClock, dt: number, fallbackBpm: number, beat: BeatSource | null): void {
    const step = Number.isFinite(dt) ? clamp(dt, 0, MAX_DT) : 0
    const fallback = clampBpm(fallbackBpm)

    if (beat === null) {
        clock.locked = false
        clock.outlier = 0
        clock.sinceTrusted = Number.POSITIVE_INFINITY
        clock.bpm = approach(clock.bpm, fallback, FIXED_TEMPO_RATE, step)
        clock.beats += (step * clock.bpm) / 60
        return
    }

    if (!isBeatTrustworthy(beat, clock.locked)) {
        clock.locked = false
        clock.outlier = 0
        // A clock that never locked follows the BPM control as briskly as
        // Fixed BPM does; one that lost its beat drifts back slowly.
        const rate = Number.isFinite(clock.sinceTrusted) ? DROPOUT_TEMPO_RATE : FIXED_TEMPO_RATE
        clock.sinceTrusted += step
        if (clock.sinceTrusted > DROPOUT_GRACE_S) clock.bpm = approach(clock.bpm, fallback, rate, step)
        clock.beats += (step * clock.bpm) / 60
        return
    }

    clock.locked = true
    clock.sinceTrusted = 0
    const factor = octaveFactor(beat.tempo, clock.bpm)
    clock.bpm = clampBpm(approach(clock.bpm, beat.tempo / factor, AUDIO_TEMPO_RATE, step))
    clock.beats += (step * clock.bpm) / 60

    // Phase error in the engine's beat units. When the engine reads half
    // the tempo its beat spans two clock beats and may fall on either, so
    // the error wraps on one clock beat; otherwise the lock would drag the
    // whole grid a beat to match whichever one the engine picked.
    const period = Math.min(1, factor)
    const raw = beat.beatPhase - (clock.beats * factor - Math.floor(clock.beats * factor))
    const error = wrapUnit(raw / period) * period
    if (Math.abs(error) <= CAPTURE_WINDOW) {
        clock.outlier = Math.max(0, clock.outlier - step)
    } else {
        clock.outlier += step
        if (clock.outlier < RELOCK_S) return
    }
    const correction = (error / factor) * (1 - Math.exp(-PHASE_PULL * step))
    const limit = MAX_SLEW * step
    clock.beats += clamp(correction, -limit, limit)
}

/** Loop length in beats for a whole number of bars. */
export function loopBeatsFor(bars: number): number {
    return Math.max(1, Math.round(bars)) * BEATS_PER_BAR
}

/** Position of the clock within the loop, in beats from the loop start. */
export function loopPosition(clock: LoopClock, loopBeats: number): number {
    return clock.beats - Math.floor(clock.beats / loopBeats) * loopBeats
}

// ── Recorder ─────────────────────────────────────────────────────────────

/** One recorded touch, replayed as a ghost on every pass of the loop. */
export interface Hit {
    /** Clock position in beats where the press landed. */
    at: number
    /** Held length in beats; grows while the press is down. */
    hold: number
    /** Palette position of the hit, 0 to 1. */
    hue: number
    /** Contact id of the press, for matching it while it is held. */
    id: string
    /** Whether the hold ended with a real lift rather than a cancel. */
    lift: boolean
    /** Clock position in beats where the finger lifted. */
    liftAt: number
    /** Whether the finger is still down. */
    live: boolean
    /**
     * Passes credited on top of the loops counted from `at`. A hold that
     * outlasted whole loops, or a change of loop length, adjusts this rather
     * than `at`, so the hit keeps its place in the pattern.
     */
    passBase: number
    /** Peak pressure seen over the hold, 0 to 1. */
    pressure: number
    /** Frame stamp of the last held press that matched this hit. */
    seen: number
    /**
     * Normalized canvas landing point. Normalized rather than pixel
     * coordinates so a recorded loop survives a canvas resize.
     */
    x0: number
    /** Normalized point under the finger, and the lift point once released. */
    x1: number
    y0: number
    y1: number
}

export interface HitPool {
    /** Every slot, allocated once; the first `count` are recorded hits. */
    hits: Hit[]
    count: number
}

function emptyHit(): Hit {
    return {
        at: 0,
        hold: 0,
        hue: 0,
        id: '',
        lift: false,
        liftAt: 0,
        live: false,
        passBase: 0,
        pressure: 0,
        seen: -1,
        x0: 0,
        x1: 0,
        y0: 0,
        y1: 0,
    }
}

export function createHitPool(capacity = HIT_CAPACITY): HitPool {
    const hits: Hit[] = []
    for (let i = 0; i < capacity; i++) hits.push(emptyHit())
    return { count: 0, hits }
}

/** Echo level of a pass: 1 for the live pass, then `GHOST_LEVEL` decaying by `feedback` per pass. */
export function ghostGain(pass: number, feedback: number): number {
    if (pass <= 0) return 1
    return GHOST_LEVEL * clamp(feedback, 0, 0.99) ** (pass - 1)
}

/** Whole loops the clock has run since the hit landed. */
export function hitLoop(hit: Hit, beats: number, loopBeats: number): number {
    return Math.floor(Math.max(0, beats - hit.at) / loopBeats)
}

/**
 * Echo pass a hit is on: 0 for the pass it was played on (through its
 * release), then 1, 2, and so on for each replay. A held hit stays on 0.
 */
export function hitPass(hit: Hit, beats: number, loopBeats: number): number {
    if (hit.live) return 0
    return Math.max(0, hitLoop(hit, beats, loopBeats) + hit.passBase)
}

/** Beats since the hit last landed in the loop; for a held hit, since it landed at all. */
export function hitAge(hit: Hit, beats: number, loopBeats: number): number {
    const elapsed = Math.max(0, beats - hit.at)
    if (hit.live) return elapsed
    return elapsed - hitLoop(hit, beats, loopBeats) * loopBeats
}

/**
 * Hold length a replay plays: the recorded hold, stopped short of the whole
 * loop. The cap applies at replay so a hold survives a shorter loop intact.
 */
export function replayHold(hit: Hit, loopBeats: number): number {
    return Math.min(hit.hold, loopBeats * MAX_HOLD_FRACTION)
}

/** Light a hit carries before echo decay; firm presses land brighter. */
export function hitWeight(hit: Hit): number {
    return 0.55 + hit.pressure * 0.45
}

/** Current brightness of a hit's replays; live hits always outrank ghosts. */
export function hitStrength(hit: Hit, beats: number, loopBeats: number, feedback: number): number {
    if (hit.live) return Number.POSITIVE_INFINITY
    return hitWeight(hit) * ghostGain(hitPass(hit, beats, loopBeats), feedback)
}

/** The held hit for a press, or `null` when that press is not down. */
export function findLiveHit(pool: HitPool, id: string): Hit | null {
    for (let i = 0; i < pool.count; i++) {
        const hit = pool.hits[i]
        if (hit.live && hit.id === id) return hit
    }
    return null
}

/**
 * Record a landing at clock position `beats`. A full pool recycles its
 * faintest released hit; when every slot is held the landing is dropped.
 */
export function recordHit(
    pool: HitPool,
    beats: number,
    x: number,
    y: number,
    pressure: number,
    hue: number,
    id: string,
    loopBeats: number,
    feedback: number,
): Hit | null {
    let slot: Hit | null = null
    if (pool.count < pool.hits.length) {
        slot = pool.hits[pool.count]
        pool.count += 1
    } else {
        let faintest = Number.POSITIVE_INFINITY
        for (let i = 0; i < pool.count; i++) {
            const strength = hitStrength(pool.hits[i], beats, loopBeats, feedback)
            if (strength < faintest) {
                faintest = strength
                slot = pool.hits[i]
            }
        }
    }
    if (slot === null) return null

    slot.at = beats
    slot.hold = 0
    slot.hue = hue - Math.floor(hue)
    slot.id = id
    slot.lift = false
    slot.liftAt = beats
    slot.live = true
    slot.passBase = 0
    slot.pressure = clamp(pressure, 0, 1)
    slot.seen = -1
    slot.x0 = x
    slot.x1 = x
    slot.y0 = y
    slot.y1 = y
    return slot
}

/** Follow a held press: its glow tracks the contact and its hold keeps growing. */
export function updateHeld(hit: Hit, beats: number, x: number, y: number, pressure: number): void {
    hit.x1 = x
    hit.y1 = y
    hit.pressure = Math.max(hit.pressure, clamp(pressure, 0, 1))
    hit.hold = Math.max(0, beats - hit.at)
}

/**
 * End a hold at clock position `beats`. `lift` marks a real lift, which
 * replays a soft release ring; a cancelled contact just lets its glow go.
 *
 * A hold that outlasted whole loops never replayed during them, so its
 * echoes count from the pass it was released in, and the first replay
 * after the lift is its first echo.
 */
export function releaseHit(hit: Hit, beats: number, lift: boolean, loopBeats: number): void {
    hit.hold = Math.max(0, beats - hit.at)
    hit.lift = lift
    hit.liftAt = Math.max(hit.at, beats)
    hit.live = false
    hit.passBase = -hitLoop(hit, beats, loopBeats)
}

/**
 * Carry released hits across a change of loop length. Each keeps its echo
 * pass, so a shorter loop does not re-age its echoes into the prune, and
 * `at` is untouched, so a pattern shrunk and grown back lands where it was.
 */
export function resizeLoop(pool: HitPool, beats: number, from: number, to: number): void {
    if (from === to) return
    for (let i = 0; i < pool.count; i++) {
        const hit = pool.hits[i]
        if (hit.live) continue
        hit.passBase += hitLoop(hit, beats, from) - hitLoop(hit, beats, to)
    }
}

function removeAt(pool: HitPool, index: number): void {
    const last = pool.count - 1
    const hit = pool.hits[index]
    pool.hits[index] = pool.hits[last]
    pool.hits[last] = hit
    pool.count = last
}

/** Drop released hits whose echoes have decayed below what an LED can show. */
export function pruneHits(pool: HitPool, beats: number, loopBeats: number, feedback: number): void {
    for (let i = pool.count - 1; i >= 0; i--) {
        if (hitStrength(pool.hits[i], beats, loopBeats, feedback) < PRUNE_LEVEL) removeAt(pool, i)
    }
}

/** Erase the recorded loop. Fingers still down stay, as the first hits of the next take. */
export function clearHits(pool: HitPool): void {
    for (let i = pool.count - 1; i >= 0; i--) {
        if (!pool.hits[i].live) removeAt(pool, i)
    }
}

/**
 * Play one frame of presses into the recorder at clock position `beats`.
 * Every landing records a hit, every lift releases one with a release ring,
 * and held presses grow their holds. `stamp` is a number unique to this
 * frame; `tint` gives a landing's palette position from its canvas point.
 */
export function playContacts(
    pool: HitPool,
    contacts: Pick<ContactFrame, 'holds' | 'lifts' | 'strikes'>,
    beats: number,
    loopBeats: number,
    feedback: number,
    stamp: number,
    tint: (nx: number, ny: number) => number,
): void {
    const { holds, lifts, strikes } = contacts
    // A press can lift and land again inside one frame. A landing on a press
    // that is still down ends that press first, with the lift that came
    // between them, so both presses play and neither swallows the other.
    let spent: Set<number> | null = null
    for (const strike of strikes) {
        const held = findLiveHit(pool, strike.id)
        if (held) {
            const used = spent
            const lift = lifts.findIndex((entry, i) => entry.id === strike.id && !used?.has(i))
            if (lift >= 0) {
                spent ??= new Set()
                spent.add(lift)
                held.x1 = lifts[lift].nx
                held.y1 = lifts[lift].ny
            }
            releaseHit(held, beats, lift >= 0, loopBeats)
        }
        recordHit(
            pool,
            beats,
            strike.nx,
            strike.ny,
            strike.pressure,
            tint(strike.nx, strike.ny),
            strike.id,
            loopBeats,
            feedback,
        )
    }
    for (let i = 0; i < lifts.length; i++) {
        const held = spent?.has(i) ? null : findLiveHit(pool, lifts[i].id)
        if (!held) continue
        held.x1 = lifts[i].nx
        held.y1 = lifts[i].ny
        releaseHit(held, beats, true, loopBeats)
    }

    // Held presses drive their live hits. A press already down when the page
    // loaded, or whose landing was dropped, records on sight.
    for (const hold of holds) {
        const hit =
            findLiveHit(pool, hold.id) ??
            recordHit(
                pool,
                beats,
                hold.nx,
                hold.ny,
                hold.pressure,
                tint(hold.nx, hold.ny),
                hold.id,
                loopBeats,
                feedback,
            )
        if (!hit) continue
        updateHeld(hit, beats, hold.nx, hold.ny, hold.pressure)
        hit.seen = stamp
    }
    // A live hit with no held press lost its lift; let it go quietly.
    for (let i = 0; i < pool.count; i++) {
        const hit = pool.hits[i]
        if (hit.live && hit.seen !== stamp) releaseHit(hit, beats, false, loopBeats)
    }
}
