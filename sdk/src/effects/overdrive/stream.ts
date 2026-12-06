/**
 * The chevron stream behind Overdrive: a one-dimensional track that every
 * strike launches a mark onto, with one shared speed that follows tempo.
 *
 * Track positions run from 0 at the origin edge to 1 at the far edge. The
 * effect page decides what a position looks like (a chevron band or a nested
 * frame); nothing here knows about pixels.
 */

/** One mark travelling the track. */
export interface Chevron {
    /** Track position of the band's centre. Negative while queued behind the origin. */
    s: number
    /** Band thickness along the track, fixed at launch from the tempo of that moment. */
    width: number
    /** Palette step. Marks struck in one run share it, so a phrase reads as one colour. */
    step: number
    /** Seconds since launch. */
    age: number
    /** Launched in overdrive: drawn doubled, in the palette's accent pair. */
    hot: boolean
}

export interface StreamSettings {
    /** Stream speed with no tempo at all, in track lengths per second. */
    drift: number
    /** Speed added at full charge, in track lengths per second. */
    boost: number
    /** Seconds for charge to fall by half once the strikes stop. */
    halfLife: number
    /**
     * Extra track a mark needs past the far edge before it is fully gone:
     * the depth its trailing wings reach back.
     */
    tail: number
    /** Band thickness with no tempo, as a share of the track. Defaults to `REST_WIDTH`. */
    width?: number
}

/** A press still down, as far as the stream cares. */
export interface StreamHold {
    id: string
    /** Render-clock time the press landed, in seconds. */
    since: number
}

export interface StreamInput {
    /** Render-clock time, in seconds. */
    time: number
    /** Seconds since the previous advance, already clamped by the caller. */
    dt: number
    /** Pressure in [0, 1] of each press that landed this frame. */
    strikes: readonly number[]
    holds: readonly StreamHold[]
}

export interface Stream {
    /** Tempo energy in [0, 1]. */
    readonly charge: number
    /** True while tempo is redlining. Marks launched now are hot. */
    readonly overdrive: boolean
    /** Marks on the track, oldest first. */
    readonly chevrons: readonly Chevron[]
    advance(input: StreamInput, settings: StreamSettings): void
}

/** Band thickness at rest, as a fraction of the track. */
export const REST_WIDTH = 0.06
/** How much thicker a band launched at full charge is. */
export const WIDTH_GROWTH = 0.4
/** Charge one full-pressure strike adds at the reference half-life. */
export const STRIKE_IMPULSE = 0.13
/**
 * Half-life the impulse is tuned at. Strikes weigh less as charge lingers
 * longer, so a given tempo settles at about the same charge whatever the
 * half-life, and the half-life only sets how quickly charge gets there.
 */
export const REFERENCE_HALF_LIFE = 0.6
/** A held press fires this often, in seconds. */
export const HOLD_INTERVAL = 0.25
/** A pause this long between strikes starts a new run, and the next colour. */
export const PHRASE_GAP_S = 0.3
/** A run that never pauses still moves to the next colour after this many marks. */
export const RUN_LENGTH = 12
/** Charge above which the stream goes into overdrive, and the level it must fall below to leave. */
export const OVERDRIVE_ON = 0.85
export const OVERDRIVE_OFF = 0.7
/** Where a hot mark's echo band sits behind its main band, centre to centre, in band widths. */
export const ECHO_OFFSET = 1.1
/** Thickness of the echo, in band widths. */
export const ECHO_WIDTH = 0.5
/** Seconds the echo takes to slide out from behind a fresh hot mark. */
export const ECHO_SLIDE_S = 0.1

/** Black between two neighbouring marks, in widths of the thicker one. */
const GAP = 1
/** The same, behind a hot mark, whose echo already takes up room. */
const HOT_GAP = 0.8
/** How far behind the origin strikes may queue before new ones are dropped. */
const QUEUE_DEPTH = 0.6
const HOLD_IMPULSE_SCALE = 0.7
const MAX_CHEVRONS = 96
const MAX_IMPULSE = 0.3

export function createStream(): Stream {
    const chevrons: Chevron[] = []
    const holdFires = new Map<string, { since: number; fired: number }>()
    let charge = 0
    let overdrive = false
    let step = -1
    let run = 0
    let quiet = Number.POSITIVE_INFINITY
    let restWidth = REST_WIDTH

    // A strike always leaves a mark. When the last one has not cleared the
    // origin yet, the new one lines up behind it and enters as room opens,
    // so a burst never smears into one block.
    const launch = (): void => {
        const width = restWidth * (1 + WIDTH_GROWTH * charge)
        let s = width / 2
        const newest = chevrons[chevrons.length - 1]
        if (newest) {
            const thicker = Math.max(newest.width, width)
            const behind = newest.hot
                ? newest.width * (ECHO_OFFSET + ECHO_WIDTH / 2) + thicker * HOT_GAP
                : newest.width / 2 + thicker * GAP
            s = Math.min(s, newest.s - behind - width / 2)
        }
        if (s < -QUEUE_DEPTH || chevrons.length >= MAX_CHEVRONS) return
        chevrons.push({ age: 0, hot: overdrive, s, step, width })
    }

    const strike = (impulse: number): void => {
        charge = Math.min(1, charge + impulse)
        if (charge >= OVERDRIVE_ON) overdrive = true
        if (quiet > PHRASE_GAP_S || run >= RUN_LENGTH) {
            step++
            run = 0
        }
        run++
        quiet = 0
        launch()
    }

    return {
        advance(input, settings) {
            const dt = Math.max(0, input.dt)
            restWidth = settings.width ?? REST_WIDTH

            // Travel is the exact integral of speed while charge decays, so
            // the stream covers the same ground at any frame rate.
            const lambda = Math.LN2 / Math.max(1e-3, settings.halfLife)
            const decay = Math.exp(-lambda * dt)
            const travel = settings.drift * dt + (settings.boost * charge * (1 - decay)) / lambda
            charge *= decay
            if (charge < 1e-4) charge = 0
            if (charge < OVERDRIVE_OFF) overdrive = false
            quiet += dt
            for (const chevron of chevrons) {
                chevron.s += travel
                // A queued mark has not been seen yet; its life starts at the origin.
                if (chevron.s + chevron.width / 2 > 0) chevron.age += dt
            }

            const impulse = Math.min(
                MAX_IMPULSE,
                (STRIKE_IMPULSE * REFERENCE_HALF_LIFE) / Math.max(1e-3, settings.halfLife),
            )
            for (const pressure of input.strikes) {
                strike(impulse * (0.4 + 0.6 * Math.max(0, Math.min(1, pressure))))
            }

            // A held press keeps firing, softer than a fresh strike, so one
            // held key cruises and a fistful of them redlines.
            for (const hold of input.holds) {
                const due = Math.floor(Math.max(0, input.time - hold.since) / HOLD_INTERVAL)
                let state = holdFires.get(hold.id)
                if (!state || state.since !== hold.since) {
                    state = { fired: 0, since: hold.since }
                    holdFires.set(hold.id, state)
                }
                if (due > state.fired) {
                    strike(impulse * HOLD_IMPULSE_SCALE)
                    state.fired = due
                }
            }
            if (holdFires.size > input.holds.length) {
                const live = new Set(input.holds.map((hold) => hold.id))
                for (const id of holdFires.keys()) {
                    if (!live.has(id)) holdFires.delete(id)
                }
            }

            // The echo trails the main band, so it is the last part to leave.
            const reach = ECHO_OFFSET + ECHO_WIDTH / 2
            while (chevrons.length > 0 && chevrons[0].s - chevrons[0].width * reach - settings.tail > 1) {
                chevrons.shift()
            }
        },
        get charge() {
            return charge
        },
        get chevrons() {
            return chevrons
        },
        get overdrive() {
            return overdrive
        },
    }
}
