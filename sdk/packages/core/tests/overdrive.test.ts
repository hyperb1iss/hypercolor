import { describe, expect, test } from 'bun:test'

import type { Stream, StreamHold, StreamSettings } from '../../../src/effects/overdrive/stream'
import {
    createStream,
    HOLD_INTERVAL,
    OVERDRIVE_OFF,
    OVERDRIVE_ON,
    PHRASE_GAP_S,
    REST_WIDTH,
    RUN_LENGTH,
    STRIKE_IMPULSE,
} from '../../../src/effects/overdrive/stream'

const SETTINGS: StreamSettings = { boost: 1.4, drift: 0.24, halfLife: 0.6, tail: 0.15 }

/** Drive a stream at a fixed frame rate, striking at the given times. */
function run(
    stream: Stream,
    options: {
        from?: number
        until: number
        fps?: number
        strikesAt?: number[]
        holds?: StreamHold[]
        settings?: StreamSettings
    },
): void {
    const dt = 1 / (options.fps ?? 60)
    const strikesAt = [...(options.strikesAt ?? [])].sort((a, b) => a - b)
    const frames = Math.round((options.until - (options.from ?? 0)) / dt)
    for (let frame = 1; frame <= frames; frame++) {
        const time = (options.from ?? 0) + frame * dt
        const strikes: number[] = []
        while (strikesAt.length > 0 && strikesAt[0] <= time + 1e-9) {
            strikesAt.shift()
            strikes.push(1)
        }
        stream.advance({ dt, holds: options.holds ?? [], strikes, time }, options.settings ?? SETTINGS)
    }
}

function everySecond(rate: number, from: number, until: number): number[] {
    const times: number[] = []
    for (let t = from; t < until - 1e-9; t += 1 / rate) times.push(t)
    return times
}

describe('overdrive stream', () => {
    test('a strike launches one mark at the origin and adds charge by pressure', () => {
        const stream = createStream()
        stream.advance({ dt: 1 / 60, holds: [], strikes: [1], time: 0 }, SETTINGS)
        expect(stream.chevrons).toHaveLength(1)
        expect(stream.charge).toBeCloseTo(STRIKE_IMPULSE, 6)
        // The band sits just inside the origin edge, visible at once.
        expect(stream.chevrons[0].s - stream.chevrons[0].width / 2).toBeCloseTo(0, 6)

        const soft = createStream()
        soft.advance({ dt: 1 / 60, holds: [], strikes: [0], time: 0 }, SETTINGS)
        expect(soft.charge).toBeLessThan(stream.charge)
        expect(soft.charge).toBeGreaterThan(0)
    })

    test('charge halves over the half-life and the frame empties to nothing', () => {
        const stream = createStream()
        stream.advance({ dt: 0, holds: [], strikes: [1, 1, 1], time: 0 }, SETTINGS)
        const start = stream.charge
        run(stream, { until: SETTINGS.halfLife })
        expect(stream.charge).toBeCloseTo(start / 2, 4)

        run(stream, { from: SETTINGS.halfLife, until: 12 })
        expect(stream.chevrons).toHaveLength(0)
        expect(stream.charge).toBe(0)
    })

    test('the stream covers the same ground at any frame rate', () => {
        const positions = [10, 30, 60, 144].map((fps) => {
            const stream = createStream()
            stream.advance({ dt: 0, holds: [], strikes: [1, 1, 1, 1], time: 0 }, SETTINGS)
            run(stream, { fps, until: 1 })
            return stream.chevrons[0].s
        })
        for (const position of positions) expect(position).toBeCloseTo(positions[0], 6)
    })

    test('faster strikes mean a faster stream', () => {
        const slow = createStream()
        const fast = createStream()
        run(slow, { strikesAt: everySecond(2, 0, 2), until: 2 })
        run(fast, { strikesAt: everySecond(8, 0, 2), until: 2 })
        expect(fast.charge).toBeGreaterThan(slow.charge * 2)

        // Speed shows as ground covered over the next instant.
        const lead = (stream: Stream): number => {
            const mark = stream.chevrons[stream.chevrons.length - 1]
            const before = mark.s
            stream.advance({ dt: 0.05, holds: [], strikes: [], time: 2.05 }, SETTINGS)
            return mark.s - before
        }
        expect(lead(fast)).toBeGreaterThan(lead(slow) * 1.5)
    })

    test('a burst queues behind the origin instead of overlapping', () => {
        const stream = createStream()
        stream.advance({ dt: 0, holds: [], strikes: [1, 1, 1, 1], time: 0 }, SETTINGS)
        expect(stream.chevrons).toHaveLength(4)
        for (let i = 1; i < stream.chevrons.length; i++) {
            const ahead = stream.chevrons[i - 1]
            const behind = stream.chevrons[i]
            const black = ahead.s - ahead.width / 2 - (behind.s + behind.width / 2)
            // At least one band width of black between neighbours.
            expect(black).toBeGreaterThanOrEqual(Math.max(ahead.width, behind.width) - 1e-9)
        }
        expect(stream.chevrons[3].s).toBeLessThan(0)
    })

    test('a flood past the queue is dropped, not stacked', () => {
        const stream = createStream()
        stream.advance({ dt: 0, holds: [], strikes: new Array(40).fill(1), time: 0 }, SETTINGS)
        expect(stream.chevrons.length).toBeLessThan(10)
        for (const chevron of stream.chevrons) expect(chevron.s).toBeGreaterThan(-0.7)
    })

    test('a held press keeps firing, and letting go stops it', () => {
        const stream = createStream()
        const hold = { id: 'key:w', since: 0 }
        stream.advance({ dt: 0, holds: [hold], strikes: [1], time: 0 }, SETTINGS)
        expect(stream.chevrons).toHaveLength(1)

        const seconds = HOLD_INTERVAL * 4.5
        run(stream, { holds: [hold], until: seconds })
        const launched = stream.chevrons.length
        expect(launched).toBe(5)

        run(stream, { from: seconds, until: seconds + 0.5 })
        expect(stream.chevrons.length).toBeLessThanOrEqual(launched)
    })

    test('a hold that re-lands under the same id fires on its own clock', () => {
        const stream = createStream()
        run(stream, { holds: [{ id: 'pointer', since: 0 }], until: 1 })
        const before = stream.chevrons.length
        // Same id, new press: nothing is owed from the old one.
        stream.advance({ dt: 1 / 60, holds: [{ id: 'pointer', since: 1 }], strikes: [], time: 1 + 1 / 60 }, SETTINGS)
        expect(stream.chevrons.length).toBe(before)
        run(stream, { from: 1 + 1 / 60, holds: [{ id: 'pointer', since: 1 }], until: 1 + HOLD_INTERVAL * 1.5 })
        expect(stream.chevrons.length).toBeGreaterThan(before)
    })

    test('overdrive latches on at the redline and off only once tempo has fallen away', () => {
        const stream = createStream()
        run(stream, { strikesAt: everySecond(4, 0, 2), until: 2 })
        expect(stream.overdrive).toBe(false)
        expect(stream.chevrons.every((chevron) => !chevron.hot)).toBe(true)

        run(stream, { from: 2, strikesAt: everySecond(11, 2, 4), until: 4 })
        expect(stream.charge).toBeGreaterThanOrEqual(OVERDRIVE_OFF)
        expect(stream.overdrive).toBe(true)
        const newest = stream.chevrons[stream.chevrons.length - 1]
        expect(newest.hot).toBe(true)

        // Charge dips under the redline at once, but the state holds until
        // it has dropped past the lower threshold.
        stream.advance({ dt: 0.15, holds: [], strikes: [], time: 4.15 }, SETTINGS)
        expect(stream.charge).toBeLessThan(OVERDRIVE_ON)
        expect(stream.charge).toBeGreaterThan(OVERDRIVE_OFF)
        expect(stream.overdrive).toBe(true)
        run(stream, { from: 4.15, until: 6 })
        expect(stream.overdrive).toBe(false)
    })

    test('a tempo settles at about the same charge whatever the half-life', () => {
        const charges = [0.3, 0.6, 1.6].map((halfLife) => {
            const stream = createStream()
            const settings = { ...SETTINGS, halfLife }
            run(stream, { settings, strikesAt: everySecond(4, 0, 8), until: 8 })
            return stream.charge
        })
        expect(Math.max(...charges) - Math.min(...charges)).toBeLessThan(0.2)
        for (const charge of charges) expect(charge).toBeLessThan(OVERDRIVE_OFF)
    })

    test('marks thicken with tempo', () => {
        const stream = createStream()
        run(stream, { strikesAt: everySecond(10, 0, 2), until: 2 })
        const newest = stream.chevrons[stream.chevrons.length - 1]
        expect(newest.width).toBeGreaterThan(REST_WIDTH * 1.2)
    })

    test('the rest width sets how thick a mark is and how far apart marks sit', () => {
        const launch = (width?: number): { spacing: number; width: number } => {
            const stream = createStream()
            const settings = { ...SETTINGS, width }
            run(stream, { settings, strikesAt: [0.01, 0.02], until: 0.05 })
            const [first, second] = stream.chevrons
            return { spacing: first.s - second.s, width: first.width }
        }
        const normal = launch()
        const doubled = launch(REST_WIDTH * 2)
        expect(doubled.width / normal.width).toBeCloseTo(2, 5)
        expect(doubled.spacing / normal.spacing).toBeCloseTo(2, 5)
    })

    test('a run of strikes shares a colour step and a pause starts the next', () => {
        const stream = createStream()
        const gap = PHRASE_GAP_S / 3
        run(stream, { strikesAt: [0, gap, gap * 2], until: gap * 2 + 0.02 })
        expect(stream.chevrons.map((chevron) => chevron.step)).toEqual([0, 0, 0])

        const resume = gap * 2 + PHRASE_GAP_S * 2
        run(stream, { from: gap * 2 + 0.02, strikesAt: [resume], until: resume + 0.02 })
        expect(stream.chevrons[stream.chevrons.length - 1].step).toBe(1)
    })

    test('an unbroken run still steps colour every few marks', () => {
        const stream = createStream()
        const fast: StreamSettings = { ...SETTINGS, boost: 4 }
        const steps = new Set<number>()
        const count = RUN_LENGTH * 2
        for (let i = 0; i < count; i++) {
            const time = i * 0.1
            stream.advance({ dt: i === 0 ? 0 : 0.1, holds: [], strikes: [1], time }, fast)
            const newest = stream.chevrons[stream.chevrons.length - 1]
            steps.add(newest.step)
        }
        expect(steps.size).toBe(2)
    })

    test('marks leave once their trailing wings clear the far edge', () => {
        const stream = createStream()
        stream.advance({ dt: 0, holds: [], strikes: [1], time: 0 }, SETTINGS)
        const mark = stream.chevrons[0]
        // Step in small frames until the band itself is past the edge.
        let time = 0
        while (mark.s - mark.width / 2 <= 1) {
            time += 1 / 60
            stream.advance({ dt: 1 / 60, holds: [], strikes: [], time }, SETTINGS)
        }
        // Its wings still trail back onto the canvas, so it stays.
        expect(stream.chevrons).toHaveLength(1)
        run(stream, { from: time, until: time + 3 })
        expect(stream.chevrons).toHaveLength(0)
    })
})
