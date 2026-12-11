/**
 * Iris - Geometric Audio Visualizer
 *
 * Mobius circle inversions, spiral dot patterns, and audio-reactive
 * geometric waves with Circle of Fifths harmonic color mapping.
 */

import { combo, effect, num } from 'hypercolor'
import shader from './fragment.glsl'
import { createIrisFrame } from './motion'

// ── Controls ────────────────────────────────────────────────────

const COLOR_SCHEMES = [
    'Aurora',
    'Cyberpunk',
    'Gold & Blue',
    'Harmonic',
    'Ice',
    'Lava',
    'Midnight Flux',
    'Neon Flux',
    'Phosphor',
    'Solar Storm',
    'Synesthesia',
    'Vaporwave',
    'Abyss Bloom',
    'Circuit Jade',
    'Orchid Signal',
    'Ruby Current',
    'Violet Glass',
] as const

const controls = {
    timeSpeed: num('Motion', [0, 100], 52, {
        tooltip: 'Travel speed through the folds',
        group: 'Iris',
    }),
    beatFlash: num('Impact', [0, 100], 28, {
        tooltip: 'How tightly the pupil closes and how bright the rim lights up on a kick',
        group: 'Iris',
    }),
    colorScheme: combo('Colors', COLOR_SCHEMES, {
        default: 'Harmonic',
        tooltip: 'Harmonic follows the circle of fifths and holds the last note during rests',
        group: 'Iris',
    }),
    glowIntensity: num('Halo', [0, 100], 28, {
        tooltip: 'Outer halo brightness and spread',
        group: 'Advanced',
    }),
    colorAccent: num('Color Split', [0, 100], 88, {
        tooltip: 'Separates hues and keeps highlights colored',
        group: 'Advanced',
    }),
    flowDrive: num('Flow', [0, 100], 58, {
        tooltip: 'Forward rush and radial twisting',
        group: 'Advanced',
    }),
    rotationSpeed: num('Rotation', [0, 100], 14, {
        tooltip: 'How far the midrange turns the folds',
        group: 'Advanced',
    }),
    wanderSpeed: num('Drift', [0, 100], 24, {
        tooltip: 'Audio-driven camera drift and pull',
        group: 'Advanced',
    }),
    scale: num('Zoom', [20, 200], 74, {
        tooltip: 'Zoom the tunnel in and out',
        group: 'Advanced',
    }),
    irisStrength: num('Ripple Density', [0, 100], 62, {
        tooltip: 'How many concentric iris bands appear',
        group: 'Advanced',
    }),
    corePulse: num('Center Beam', [0, 100], 46, {
        tooltip: 'Thickness and pulse of the bright center spine',
        group: 'Advanced',
    }),
    bandSharpness: num('Band Sharpness', [0, 100], 58, {
        tooltip: 'Soft folds at low values, crisp contour bands at high values',
        group: 'Advanced',
    }),
    particleDensity: num('Particle Fabric', [0, 100], 44, {
        tooltip: 'Amount of particle grain woven through the geometry',
        group: 'Advanced',
    }),
}

// ── Effect ──────────────────────────────────────────────────────

export default effect('Iris', shader, controls, {
    audio: true,
    description: 'A kick closes the pupil. High notes trace the rim while the folds turn with the music.',

    frame: createIrisFrame(),

    presets: [
        {
            controls: {
                bandSharpness: 28,
                beatFlash: 12,
                colorAccent: 78,
                colorScheme: 'Lava',
                corePulse: 68,
                flowDrive: 36,
                glowIntensity: 34,
                irisStrength: 46,
                particleDensity: 18,
                rotationSpeed: 4,
                scale: 126,
                timeSpeed: 28,
                wanderSpeed: 12,
            },
            description: 'Broad ember folds and a slow cathedral spine for low-end ritual tracks.',
            name: 'Cathedral Ember',
        },
        {
            controls: {
                bandSharpness: 62,
                beatFlash: 24,
                colorAccent: 94,
                colorScheme: 'Harmonic',
                corePulse: 44,
                flowDrive: 42,
                glowIntensity: 24,
                irisStrength: 64,
                particleDensity: 34,
                rotationSpeed: 18,
                scale: 78,
                timeSpeed: 46,
                wanderSpeed: 28,
            },
            description:
                'The musical mode preset: stained-glass fifths with clear color separation and restrained bloom.',
            name: 'Fifths In Glass',
        },
        {
            controls: {
                bandSharpness: 74,
                beatFlash: 48,
                colorAccent: 86,
                colorScheme: 'Orchid Signal',
                corePulse: 34,
                flowDrive: 58,
                glowIntensity: 38,
                irisStrength: 70,
                particleDensity: 78,
                rotationSpeed: 36,
                scale: 68,
                timeSpeed: 62,
                wanderSpeed: 42,
            },
            description: 'Orchid, fuchsia, and ice-cyan bands for glossy synths and faster treble detail.',
            name: 'Orchid Relay',
        },
        {
            controls: {
                bandSharpness: 20,
                beatFlash: 4,
                colorAccent: 58,
                colorScheme: 'Phosphor',
                corePulse: 28,
                flowDrive: 22,
                glowIntensity: 48,
                irisStrength: 38,
                particleDensity: 24,
                rotationSpeed: 2,
                scale: 154,
                timeSpeed: 18,
                wanderSpeed: 18,
            },
            description: 'Soft phosphor scanlines and breathing rings for the calmest side of Iris.',
            name: 'Phosphor Dream',
        },
        {
            controls: {
                bandSharpness: 48,
                beatFlash: 18,
                colorAccent: 84,
                colorScheme: 'Abyss Bloom',
                corePulse: 36,
                flowDrive: 64,
                glowIntensity: 30,
                irisStrength: 56,
                particleDensity: 42,
                rotationSpeed: 12,
                scale: 96,
                timeSpeed: 38,
                wanderSpeed: 34,
            },
            description: 'Deep indigo water, electric azure edges, and a soft jade drift through the tunnel.',
            name: 'Pelagic Bloom',
        },
        {
            controls: {
                bandSharpness: 82,
                beatFlash: 88,
                colorAccent: 90,
                colorScheme: 'Solar Storm',
                corePulse: 72,
                flowDrive: 86,
                glowIntensity: 44,
                irisStrength: 86,
                particleDensity: 74,
                rotationSpeed: 58,
                scale: 52,
                timeSpeed: 82,
                wanderSpeed: 62,
            },
            description: 'The festival preset: brass heat, blue counter-light, and hard pulses on every drop.',
            name: 'Solar Choir',
        },
        {
            controls: {
                bandSharpness: 18,
                beatFlash: 0,
                colorAccent: 66,
                colorScheme: 'Ice',
                corePulse: 22,
                flowDrive: 14,
                glowIntensity: 56,
                irisStrength: 34,
                particleDensity: 10,
                rotationSpeed: 0,
                scale: 168,
                timeSpeed: 16,
                wanderSpeed: 10,
            },
            description: 'Glacial, sparse, and nearly still, with a cold halo and minimal rhythmic intrusion.',
            name: 'Glacier Hymnal',
        },
        {
            controls: {
                bandSharpness: 86,
                beatFlash: 32,
                colorAccent: 86,
                colorScheme: 'Circuit Jade',
                corePulse: 32,
                flowDrive: 52,
                glowIntensity: 22,
                irisStrength: 66,
                particleDensity: 64,
                rotationSpeed: 24,
                scale: 72,
                timeSpeed: 58,
                wanderSpeed: 26,
            },
            description: 'Sharper contour bands and emerald-cyan circuitry for precise, technical rhythms.',
            name: 'Jade Lattice',
        },
        {
            controls: {
                bandSharpness: 68,
                beatFlash: 36,
                colorAccent: 92,
                colorScheme: 'Ruby Current',
                corePulse: 52,
                flowDrive: 44,
                glowIntensity: 26,
                irisStrength: 58,
                particleDensity: 30,
                rotationSpeed: 20,
                scale: 84,
                timeSpeed: 54,
                wanderSpeed: 18,
            },
            description: 'Ruby pressure with cobalt relief: warm, dramatic, and still clearly split into color bands.',
            name: 'Ruby Meridian',
        },
        {
            controls: {
                bandSharpness: 92,
                beatFlash: 62,
                colorAccent: 82,
                colorScheme: 'Neon Flux',
                corePulse: 38,
                flowDrive: 68,
                glowIntensity: 18,
                irisStrength: 94,
                particleDensity: 96,
                rotationSpeed: 88,
                scale: 28,
                timeSpeed: 96,
                wanderSpeed: 78,
            },
            description: 'The maximal preset: fast spin, dense particle fabric, and razor neon edges.',
            name: 'Collider Bloom',
        },
        {
            controls: {
                bandSharpness: 68,
                beatFlash: 46,
                colorAccent: 88,
                colorScheme: 'Violet Glass',
                corePulse: 40,
                flowDrive: 55,
                glowIntensity: 22,
                irisStrength: 58,
                particleDensity: 20,
                rotationSpeed: 20,
                scale: 74,
                timeSpeed: 56,
                wanderSpeed: 8,
            },
            description: 'Violet folds, a crisp cyan edge and a pupil that snaps shut on the kick.',
            name: 'Aperture',
        },
        {
            controls: {
                bandSharpness: 22,
                beatFlash: 70,
                colorAccent: 94,
                colorScheme: 'Ruby Current',
                corePulse: 24,
                flowDrive: 65,
                glowIntensity: 6,
                irisStrength: 76,
                particleDensity: 8,
                rotationSpeed: 26,
                scale: 64,
                timeSpeed: 72,
                wanderSpeed: 4,
            },
            description: 'Sharp red and cobalt contours, dark gaps and a hard kick.',
            name: 'Cut',
        },
        {
            controls: {
                bandSharpness: 30,
                beatFlash: 15,
                colorAccent: 82,
                colorScheme: 'Harmonic',
                corePulse: 40,
                flowDrive: 26,
                glowIntensity: 24,
                irisStrength: 32,
                particleDensity: 14,
                rotationSpeed: 8,
                scale: 60,
                timeSpeed: 28,
                wanderSpeed: 16,
            },
            description: 'Broad, slow folds shift color as the harmony changes.',
            name: 'Afterhours',
        },
    ],

    setup: (ctx) => {
        ctx.registerUniform('iHarmonicTurns', 0.625)
        ctx.registerUniform('iPupilRadius', 0.088)
        ctx.registerUniform('iTrebleArc', 0)
        ctx.registerUniform('iRingPhase', 0)
        ctx.registerUniform('iRipplePhase', 0)
        ctx.registerUniform('iAudioTime', 0)
        ctx.registerUniform('iBeatRotation', 0)
        ctx.registerUniform('iBeatZoom', 1)
        ctx.registerUniform('iSmoothMouse', [0, 0])
        ctx.registerUniform('iRadialFlow', 0)
        ctx.registerUniform('iFlowVelocity', 0)
        ctx.registerUniform('iGlowEnergy', 0.7)
        ctx.registerUniform('iCoreEnergy', 0.8)
        ctx.registerUniform('iIrisEnergy', 0.85)
        ctx.registerUniform('iSubBassDisplace', [0, 0])
        ctx.registerUniform('iBeatAnticipation', 0)
        ctx.registerUniform('iBeatFlashOnset', 0)
    },
})
