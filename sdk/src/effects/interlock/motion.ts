import { type ShaderContext, smoothstep } from 'hypercolor'

export function createInterlockFrame() {
    let previous: number | undefined
    let pressure = 0

    return (ctx: Pick<ShaderContext, 'audio' | 'setUniform'>, time: number) => {
        const dt = time - (previous ?? time)
        previous = time
        const audio = ctx.audio

        // Keep the release alive across short rests, even if the noise gate
        // closes. A repeated snapshot holds the blades without firing again.
        pressure = Math.max(audio?.beatPulse ?? 0, dt >= 0 ? pressure - dt / 0.32 : 0)
        const strike = smoothstep(0, 0.78, pressure)
        const breath = 0.36 + 0.09 * Math.sin(time * 1.6)
        ctx.setUniform('iAudioOpening', breath * (1 - strike))
        ctx.setUniform('iAudioStrike', strike)

        // Hide the return stroke as phase wraps. Only a locked beat places
        // the crosscut, so a lone hat never closes the shutters.
        const offset = (audio?.beatPhase ?? 0) - 0.5
        const lock = smoothstep(0.25, 0.8, audio?.beatConfidence ?? 0)
        ctx.setUniform('iAudioPosition', 2.1 * offset)
        ctx.setUniform('iAudioNotch', lock * (1 - smoothstep(0.17, 0.35, Math.abs(offset))))
    }
}
