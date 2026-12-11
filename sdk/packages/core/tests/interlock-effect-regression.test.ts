import { describe, expect, test } from 'bun:test'

import { createInterlockFrame } from '../../../src/effects/interlock/motion'
import { getAudioData } from '../src/audio'

function replay() {
    const frame = createInterlockFrame()
    const audio = getAudioData()
    const uniforms: Record<string, number> = {}
    const ctx: Parameters<typeof frame>[0] = {
        audio,
        setUniform(name, value) {
            if (typeof value === 'number') uniforms[name] = value
        },
    }
    return (time: number, samples: Partial<typeof audio> = {}) => {
        Object.assign(audio, getAudioData(), samples)
        frame(ctx, time)
        return { ...uniforms }
    }
}

describe('Interlock shutters', () => {
    test('the first kick closes both halves and a held snapshot cannot fire again', () => {
        const tick = replay()
        expect(tick(0).iAudioOpening).toBeGreaterThan(0)
        for (const time of [0.1, 0.12, 0.14]) {
            expect(tick(time, { beatPulse: 1 }).iAudioOpening).toBe(0)
        }
        const release = tick(0.3, { beatPulse: 0.2 })
        expect(release.iAudioStrike).toBeGreaterThan(0)
        expect(release.iAudioStrike).toBeLessThan(1)
        expect(tick(0.47).iAudioStrike).toBe(0)
    })

    test('the notch crosses the seam halfway through a locked beat without closing the gap', () => {
        const tick = replay()
        const phase = (beatPhase: number) => tick(beatPhase / 2, { beatConfidence: 0.9, beatPhase, onsetPulse: 1 })
        expect(phase(0).iAudioNotch).toBe(0)
        expect(phase(0.36).iAudioPosition).toBeLessThan(0)
        const middle = phase(0.5)
        expect(middle.iAudioNotch).toBe(1)
        expect(middle.iAudioPosition).toBe(0)
        expect(middle.iAudioOpening).toBeGreaterThan(0.25)
        expect(middle.iAudioStrike).toBe(0)
        expect(phase(0.64).iAudioPosition).toBeGreaterThan(0)
        expect(phase(0.99).iAudioNotch).toBe(0)
        expect(tick(0.75, { beatConfidence: 0.1, beatPhase: 0.5 }).iAudioNotch).toBe(0)
    })

    test('idle travel and release timing hold across frame rates and tier changes', () => {
        function measure(tiers: number[]) {
            const tick = replay()
            let travel = 0
            let last = tick(0).iAudioOpening
            for (let second = 0; second < 10; second++) {
                const fps = tiers[second % tiers.length]
                for (let frame = 1; frame <= fps; frame++) {
                    const current = tick(second + frame / fps).iAudioOpening
                    travel += Math.abs(current - last)
                    last = current
                }
            }
            tick(10, { beatPulse: 1 })
            for (let frame = 1; frame < tiers[0] * 0.2; frame++) tick(10 + frame / tiers[0])
            return { strike: tick(10.2).iAudioStrike, travel }
        }
        const reference = measure([60])
        expect(reference.travel).toBeGreaterThan(0.5)
        for (const tiers of [[10], [20], [30], [45], [10, 60, 20, 45, 30]]) {
            const result = measure(tiers)
            expect(Math.abs(result.travel / reference.travel - 1)).toBeLessThan(0.02)
            expect(result.strike).toBeCloseTo(reference.strike, 5)
        }
    })

    test('a reset or pause clears the strike without affecting other renderers', () => {
        const tick = replay()
        tick(4, { beatPulse: 1 })
        expect(replay()(4.05).iAudioStrike).toBe(0)
        expect(tick(0).iAudioStrike).toBe(0)
        tick(1, { beatPulse: 1 })
        expect(tick(120).iAudioStrike).toBe(0)
    })
})
