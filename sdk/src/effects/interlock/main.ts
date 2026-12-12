import { color, effect, num } from 'hypercolor'

import shader from './fragment.glsl'
import { createInterlockFrame } from './motion'

export default effect(
    'Interlock',
    shader,
    {
        travel: num('Travel', [0, 100], 72, {
            tooltip: 'How far the shutters open between kicks',
        }),
        blades: color('Shutters', '#00eeff'),
        accent: color('Offbeat', '#ff00cc'),
    },
    {
        audio: true,
        description: 'Two shutters snap together on the kick. A bright notch slips through on the offbeat.',
        frame: createInterlockFrame(),
        setup(ctx) {
            ctx.registerUniform('iAudioOpening', 0.3)
            ctx.registerUniform('iAudioStrike', 0)
            ctx.registerUniform('iAudioPosition', 0)
            ctx.registerUniform('iAudioNotch', 0)
        },
    },
)
