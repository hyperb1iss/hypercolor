import { describe, expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { createIrisFrame } from '../../../src/effects/iris/motion'
import { getAudioData } from '../src/audio'

const main = readFileSync(resolve(import.meta.dirname, '../../../src/effects/iris/main.ts'), 'utf8')
const shader = readFileSync(resolve(import.meta.dirname, '../../../src/effects/iris/fragment.glsl'), 'utf8')

describe('iris effect regressions', () => {
    test('keeps user-facing controls descriptive', () => {
        expect(main).toContain("glowIntensity: num('Halo'")
        expect(main).toContain("colorAccent: num('Color Split'")
        expect(main).toContain("scale: num('Zoom'")
        expect(main).toContain("irisStrength: num('Ripple Density'")
        expect(main).toContain("corePulse: num('Center Beam'")
        expect(main).toContain("bandSharpness: num('Band Sharpness'")
        expect(main).toContain("particleDensity: num('Particle Fabric'")
    })

    test('exposes the expanded palette set and curated presets', () => {
        expect(main).toContain("'Abyss Bloom'")
        expect(main).toContain("'Circuit Jade'")
        expect(main).toContain("'Orchid Signal'")
        expect(main).toContain("'Ruby Current'")
        expect(main).toContain("name: 'Cathedral Ember'")
        expect(main).toContain("name: 'Fifths In Glass'")
        expect(main).toContain("name: 'Orchid Relay'")
        expect(main).toContain("name: 'Pelagic Bloom'")
        expect(main).toContain("name: 'Jade Lattice'")
        expect(main).toContain("name: 'Collider Bloom'")
        for (const name of ['Aperture', 'Cut', 'Afterhours']) {
            expect(main).toContain(`name: '${name}'`)
        }
    })

    test('binds the motion uniforms and keeps the raw degree mapping out of every palette', () => {
        expect(shader).not.toContain('iAudioHarmonicHue')
        for (const name of ['iHarmonicTurns', 'iPupilRadius', 'iTrebleArc', 'iRingPhase', 'iRipplePhase']) {
            expect(main).toContain(`ctx.registerUniform('${name}',`)
            expect(shader).toContain(`uniform float ${name};`)
            expect(shader.match(new RegExp(name, 'g'))?.length).toBeGreaterThan(1)
        }
    })

    test('compresses highlights without ACES tonemapping', () => {
        expect(shader).toContain('vec3 compressPeak(vec3 color, float limit)')
        expect(shader).toContain('c = compressPeak(c, 0.88);')
        expect(shader).toContain('c = compressPeak(c, 0.92);')
        expect(shader).not.toContain('vec3 acesToneMap')
        expect(shader).not.toContain('c = acesToneMap(c);')
    })

    test('keeps low-detail regions dark instead of flooding the frame', () => {
        expect(shader).toContain('return (1.0 - pow(abs(s), w)) * c * pow(g, d) * 3.9;')
        expect(shader).toContain('float flowBlend = clamp(iFlowVelocity * 0.52, 0.0, 0.34);')
        expect(shader).toContain('c *= mix(0.26, 1.0, detailFactor);')
        expect(shader).toContain('c = mix(c, fallback * 0.42, lowStructure * 0.07);')
    })
})

function replay() {
    const frame = createIrisFrame()
    const uniforms: Record<string, number> = {}
    const audio = getAudioData()
    const controls = { beatFlash: 28, flowDrive: 58, rotationSpeed: 14, timeSpeed: 52 }
    const ctx: Parameters<typeof frame>[0] = {
        audio,
        controls,
        setUniform(name, value) {
            if (typeof value === 'number') uniforms[name] = value
        },
    }
    let time = 0
    frame(ctx, time)
    return {
        advance(seconds: number, fps = 60) {
            const steps = Math.max(1, Math.round(seconds * fps))
            for (let i = 0; i < steps; i++) {
                time += seconds / steps
                frame(ctx, time)
            }
        },
        audio,
        controls,
        uniforms,
    }
}

describe('Iris motion', () => {
    test('preserves idle travel across all render tiers and live tier changes', () => {
        const reference = replay()
        reference.advance(10)
        for (const tiers of [[10], [20], [30], [45], [60], [10, 60, 45, 20, 30]]) {
            const run = replay()
            for (const fps of tiers) run.advance(10 / tiers.length, fps)
            for (const key of ['iAudioTime', 'iBeatRotation', 'iRadialFlow']) {
                expect(run.uniforms[key] / reference.uniforms[key]).toBeCloseTo(1, 2)
            }
        }
    })

    test('does not replay a suspend gap or run backwards on clock reset', () => {
        const run = replay()
        run.advance(1)
        const previous = run.uniforms.iBeatRotation
        run.advance(30, 0)
        run.advance(-30)
        expect(run.uniforms.iBeatRotation).toBe(previous)
        run.advance(0.1, 10)
        expect(run.uniforms.iBeatRotation).toBeCloseTo(previous * 1.1, 5)
    })

    test('maps all twelve pitches to fifths in turns even with chromatic engine degrees', () => {
        const fifths = [0, 7, 2, 9, 4, 11, 6, 1, 8, 3, 10, 5]
        for (const [step, pitch] of fifths.entries()) {
            const run = replay()
            run.audio.levelLinear = 0.55
            run.audio.dominantPitch = pitch
            run.audio.dominantPitchConfidence = 1
            run.audio.harmonicHue = pitch * 30
            run.advance(3)
            expect(run.uniforms.iHarmonicTurns).toBeGreaterThanOrEqual(0)
            expect(run.uniforms.iHarmonicTurns).toBeLessThan(1)
            const distance = Math.abs(run.uniforms.iHarmonicTurns - step / 12)
            expect(Math.min(distance, 1 - distance)).toBeLessThan(0.001)
        }
    })

    test('holds through rests, weak pitches and brief outliers, then crosses the hue seam the short way', () => {
        const run = replay()
        Object.assign(run.audio, { dominantPitch: 5, dominantPitchConfidence: 0.9, levelLinear: 0.4 })
        run.advance(3)
        const previous = run.uniforms.iHarmonicTurns
        run.audio.dominantPitch = 2
        run.advance(0.05)
        run.audio.levelLinear = 0
        run.advance(1)
        run.audio.levelLinear = 0.4
        run.audio.dominantPitchConfidence = 0.1
        run.advance(1)
        expect(run.uniforms.iHarmonicTurns).toBe(previous)
        run.audio.dominantPitchConfidence = 1
        run.audio.dominantPitch = 7
        run.advance(0.15)
        expect(run.uniforms.iHarmonicTurns).toBeGreaterThan(previous)
        run.advance(1)
        expect(run.uniforms.iHarmonicTurns).toBeLessThan(0.09)
    })

    test('a kick closes the pupil, sustained bass opens it and a high transient cuts the rim', () => {
        const run = replay()
        run.advance(1)
        const idle = run.uniforms.iPupilRadius
        run.audio.beatPulse = 1
        run.advance(1 / 60)
        expect(run.uniforms.iPupilRadius).toBeLessThan(idle * 0.7)
        run.audio.beatPulse = 0
        run.audio.bassEnv = 1
        run.advance(0.4)
        expect(run.uniforms.iPupilRadius).toBeGreaterThan(idle)
        expect(run.uniforms.iTrebleArc).toBe(0)
        run.audio.spectralFluxBands[2] = 0.9
        run.advance(1 / 60)
        expect(run.uniforms.iTrebleArc).toBeGreaterThan(0.5)
        run.audio.spectralFluxBands[2] = 0
        run.advance(0.4)
        expect(run.uniforms.iTrebleArc).toBeLessThan(0.05)
    })

    test('a tempo or flow change late in a set advances from the current phase', () => {
        const run = replay()
        run.advance(180, 10)
        const ring = run.uniforms.iRingPhase
        const ripple = run.uniforms.iRipplePhase
        run.audio.tempo = 160
        run.controls.flowDrive = 99
        run.advance(1 / 60)
        expect((run.uniforms.iRingPhase - ring + 1) % 1).toBeCloseTo(160 / 60 / 10 / 60, 5)
        expect(Math.cos(run.uniforms.iRipplePhase - ripple)).toBeGreaterThan(Math.cos(1))
    })
})
