import { pitchClassToHue, type ShaderContext } from 'hypercolor'

function lerp(a: number, b: number, t: number): number {
    return a + (b - a) * t
}

function hashNoise(x: number, seed: number): number {
    const n = Math.sin(x * 127.1 + seed * 311.7) * 43758.5453
    return (n - Math.floor(n)) * 2 - 1
}

function smoothNoise(x: number, seed: number): number {
    const i = Math.floor(x)
    const f = x - i
    return lerp(hashNoise(i, seed), hashNoise(i + 1, seed), f * f * (3 - 2 * f))
}

function approach(current: number, target: number, dt: number, attack: number, release = attack): number {
    const rate = target > current ? attack : release
    return lerp(current, target, 1 - Math.exp(-rate * dt))
}

function slider(raw: unknown, fallback: number, min = 0, max = 100): number {
    const value = typeof raw === 'number' && Number.isFinite(raw) ? raw : fallback
    return Math.max(0, Math.min(1, (value - min) / (max - min)))
}

/** Keep the clock and harmonic memory local to one renderer. */
export function createIrisFrame() {
    let lastTime: number | undefined
    let pitch = -1
    let pitchAge = 0
    let hue = 0.625
    let kick = 0
    let trebleArc = 0
    let bass = 0
    let mid = 0
    let treble = 0
    let level = 0
    let anticipation = 0
    let flow = 0
    let radialFlow = 0
    let rotation = 0
    let audioTime = 0
    let ripplePhase = 0
    let ringPhase = 0
    let wanderTime = 0
    let wanderX = 0
    let wanderY = 0

    return (ctx: Pick<ShaderContext, 'audio' | 'controls' | 'setUniform'>, time: number) => {
        const elapsed = time - (lastTime ?? time)
        lastTime = time
        const audio = ctx.audio
        if (!audio) return

        // A suspended renderer has no audio history for the gap. Resume from the visible phase.
        const gap = !Number.isFinite(elapsed) || elapsed < 0 || elapsed > 0.5
        const dt = gap ? 0 : elapsed
        const raw = ctx.controls
        const scale = lerp(1, 9.4, slider(raw.scale, 74, 20, 200) ** 0.9)
        const speed = lerp(0.18, 3.4, slider(raw.timeSpeed, 52) ** 0.95)
        const spin = 3.6 * slider(raw.rotationSpeed, 14) ** 1.1
        const drive = 4 * slider(raw.flowDrive, 58) ** 0.85
        const impact = 1.65 * slider(raw.beatFlash, 28) ** 0.75
        const wander = slider(raw.wanderSpeed, 24) ** 0.85
        const density = lerp(0.18, 4.8, slider(raw.irisStrength, 62) ** 0.9)
        const [fluxBass, fluxMid, fluxTreble] = audio.spectralFluxBands

        // The bridge's harmonicHue is chromatic degrees. Iris follows fifths, in turns.
        // Require a stable note before moving and freeze immediately on a rest.
        const note = audio.dominantPitch
        const voiced = audio.levelLinear > 0.01 && audio.dominantPitchConfidence >= 0.35
        if (gap || !voiced || !Number.isInteger(note) || note < 0 || note >= 12) {
            pitch = -1
            pitchAge = 0
        } else if (pitch !== note) {
            pitch = note
            pitchAge = 0
        } else {
            pitchAge += dt
            if (pitchAge > 0.08) {
                const glide = Math.min(dt, pitchAge - 0.08)
                const delta = pitchClassToHue(pitch) / 360 - hue
                hue = (hue + approach(0, delta - Math.round(delta), glide, 5) + 1) % 1
            }
        }

        // A peak hold follows the engine's decaying pulse without retriggering per frame.
        const attack = Math.max(audio.beatPulse, audio.onsetPulse * fluxBass)
        kick = Math.max(attack, gap ? 0 : kick * Math.exp(-9 * dt))
        trebleArc = Math.max(fluxTreble - fluxBass * 0.5, gap ? 0 : trebleArc * Math.exp(-10 * dt))
        const flash = kick * impact
        const lead = Math.max(0, (audio.beatPhase - 0.7) / 0.3) * audio.beatConfidence
        anticipation = approach(anticipation, lead, dt, 5)
        ringPhase = (ringPhase + (dt * Math.max(audio.tempo, 30)) / 600) % 1

        // A change of speed only affects future motion.
        // Substeps keep the coupled envelopes in sync even at the 100 ms render tier.
        const steps = Math.ceil(dt * 60)
        const step = dt / Math.max(1, steps)
        for (let i = 0; i < steps; i++) {
            level = approach(level, audio.levelShort, step, 5, 1.8)
            bass = approach(bass, audio.bassEnv, step, 6, 1.5)
            mid = approach(mid, audio.midEnv, step, 7, 2)
            treble = approach(treble, audio.trebleEnv, step, 8, 2.5)
            flow = approach(flow, drive * (0.325 + level * 0.5 + audio.momentum * 0.2), step, 6, 1.8)

            const travel = step * speed * (0.4 + level * 0.45 + audio.momentum * 0.2 + audio.brightness * 0.1)
            audioTime += travel
            radialFlow += step * flow
            rotation += step * spin * (0.4 + mid * 0.85)
            ripplePhase += step * flow * (4.4 + density * 6) - travel * (0.35 + flow * 0.6 + mid * 0.8)
            wanderTime += travel * (0.08 + wander * 1.54 + audio.momentum * 0.08)
        }

        ripplePhase %= 2 * Math.PI

        const amplitude = wander * (0.75 + wander * 0.35)
        const x = (smoothNoise(wanderTime, 0) + bass * 0.35) * amplitude
        const y = (smoothNoise(wanderTime, 123.45) + treble * 0.35) * amplitude
        wanderX = approach(wanderX, x, dt, 1.4 + wander * 3.52)
        wanderY = approach(wanderY, y, dt, 1.4 + wander * 3.52)

        ctx.setUniform('iScale', scale)
        ctx.setUniform('iGlowIntensity', 1.15 * slider(raw.glowIntensity, 28) ** 1.25)
        ctx.setUniform('iIrisStrength', density)
        ctx.setUniform('iCorePulse', lerp(0.15, 4.6, slider(raw.corePulse, 46) ** 0.92))
        ctx.setUniform('iFlowDrive', drive * (0.45 + 0.45 * level))
        ctx.setUniform('iColorAccent', lerp(0.25, 2.5, slider(raw.colorAccent, 88) ** 0.9) * (0.8 + level * 0.2))
        ctx.setUniform('iBandSharpness', lerp(0.18, 4.2, slider(raw.bandSharpness, 58) ** 0.78))
        ctx.setUniform('iParticleDensity', slider(raw.particleDensity, 44) ** 0.85 * (0.55 + treble * 0.45))
        ctx.setUniform('iBeatFlashOnset', flash)
        ctx.setUniform('iPupilRadius', Math.max(0.018, 0.088 + bass * 0.04 - flash * 0.075))
        ctx.setUniform('iTrebleArc', trebleArc)
        ctx.setUniform('iHarmonicTurns', hue)
        ctx.setUniform('iRingPhase', ringPhase)
        ctx.setUniform('iRipplePhase', ripplePhase)
        ctx.setUniform('iAudioTime', audioTime)
        ctx.setUniform('iBeatRotation', rotation)
        ctx.setUniform('iBeatZoom', 1 + bass * 0.2 + level * 0.08)
        ctx.setUniform('iSmoothMouse', [wanderX, wanderY])
        ctx.setUniform('iRadialFlow', radialFlow)
        ctx.setUniform('iFlowVelocity', flow)
        ctx.setUniform('iGlowEnergy', 0.28 + level * 0.28 + flash * 0.3 + treble * 0.18)
        ctx.setUniform('iCoreEnergy', 0.65 + bass * 0.75 + flash * 0.25)
        ctx.setUniform('iIrisEnergy', 0.7 + mid * 0.6 + fluxMid * 0.4)
        ctx.setUniform('iBeatAnticipation', anticipation)
        ctx.setUniform('iSubBassDisplace', [Math.cos(audioTime) * bass * 0.008, Math.sin(audioTime) * bass * 0.008])
    }
}
