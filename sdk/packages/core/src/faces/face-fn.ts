/**
 * face() — declarative display face API.
 *
 * Mirrors the pattern of effect() and canvas() but targets LCD displays.
 * Produces DOM-aware faces with sensor data access, canvas overlay for
 * custom drawing, and automatic display-resolution scaling.
 *
 * @example
 * ```typescript
 * import { face, sensor, color, arcGauge, palette } from 'hypercolor'
 *
 * export default face('System Monitor', {
 *     cpuSensor: sensor('CPU Sensor', 'cpu_temp'),
 *     accent:    color('Accent', palette.neonCyan),
 * }, {
 *     description: 'Animated system dashboard',
 *     designBasis: { width: 480, height: 480 },
 * }, (ctx) => {
 *     // Setup: create DOM, initialize state
 *     return (time, controls, sensors) => {
 *         // Update: draw each frame
 *         const temp = sensors.read(controls.cpuSensor as string)
 *         arcGauge(ctx.ctx, { cx: 240, cy: 240, radius: 100, ... })
 *     }
 * })
 * ```
 */

import { getControlValue } from '../controls/helpers'
import type { ControlMap } from '../controls/infer'
import { inferControl } from '../controls/infer'
import { deriveLabel } from '../controls/names'
import { isControlSpec } from '../controls/specs'
import type { DesignBasis } from '../math/scale'
import { hostFrameTimeSeconds } from '../runtime'
import type { FaceContext, FaceUpdateFn } from './context'
import { buildAudioAccessor, buildFaceDataSources, buildSensorAccessor, resolveDisplayInfo } from './context'

// ── Types ───────────────────────────────────────────────────────────────

/** Options for the face() declaration. */
export interface FaceOptions {
    description?: string
    author?: string
    /** Design resolution the face is authored against (default: 480x480). */
    designBasis?: DesignBasis
    /** Whether this face is designed for circular displays. */
    circular?: boolean
    /** Opt into live audio analysis (`engine.audio`). Marks the built
     *  face audio-reactive so the renderer injects per-frame data. */
    audio?: boolean
    /** Opt into now-playing data (`engine.media`) via the MPRIS source. */
    media?: boolean
    /** Opt into network throughput data (`engine.net`), refreshed at 1 Hz. */
    net?: boolean
    /**
     * Sites this face fetches from, such as `api.weather.gov`, or
     * `*.example.org` for every host under a domain. Effects have no network
     * access until the owner allows the sites named here.
     */
    network?: string[]
    /** Opt into rig lighting state (`engine.lighting`): scene, effects,
     *  dominant colors. */
    lighting?: boolean
    /** Per-shape setup overrides. Resolution: exact shape variant, then
     *  the base setup function. */
    variants?: FaceVariants
    /** Named presets with control overrides. */
    presets?: FacePresetDef[]
}

export interface FacePresetDef {
    id?: string
    name: string
    description?: string
    controls: Record<string, unknown>
}

/** Face setup function — receives context, returns update function. */
type FaceSetupFn = (ctx: FaceContext) => FaceUpdateFn

/** Per-shape setup overrides, chosen by the resolved display shape. */
export interface FaceVariants {
    round?: FaceSetupFn
    square?: FaceSetupFn
    wide?: FaceSetupFn
    tall?: FaceSetupFn
}

// ── Resolved control ────────────────────────────────────────────────────

interface ResolvedFaceControl {
    key: string
    spec: import('../controls/specs').ControlSpec
}

interface ResolvedFaceFontControl {
    key: string
    defaultFamily: string
}

function resolveFaceControls(controls: ControlMap): ResolvedFaceControl[] {
    const resolved: ResolvedFaceControl[] = []
    for (const [key, value] of Object.entries(controls)) {
        const spec = isControlSpec(value) ? value : inferControl(key, value, deriveLabel(key))
        resolved.push({ key, spec })
    }
    return resolved
}

function resolveControlValues(controls: ResolvedFaceControl[]): Record<string, unknown> {
    const result: Record<string, unknown> = {}
    for (const ctrl of controls) {
        result[ctrl.key] = getControlValue(ctrl.key, ctrl.spec.defaultValue)
    }
    return result
}

function resolveFaceFontControls(controls: ResolvedFaceControl[]): ResolvedFaceFontControl[] {
    const resolved: ResolvedFaceFontControl[] = []
    for (const ctrl of controls) {
        if (ctrl.spec.__type !== 'combobox') continue
        const key = ctrl.key.toLowerCase()
        const label = ctrl.spec.label.toLowerCase()
        if (!key.includes('font') && !label.includes('font')) continue
        if (typeof ctrl.spec.defaultValue !== 'string' || ctrl.spec.defaultValue.length === 0) continue
        resolved.push({
            defaultFamily: ctrl.spec.defaultValue,
            key: ctrl.key,
        })
    }
    return resolved
}

function resolveFaceFontFamilies(
    controls: ResolvedFaceFontControl[],
    controlValues: Record<string, unknown>,
): string[] {
    const families = new Set<string>()
    for (const ctrl of controls) {
        const selectedFamily = controlValues[ctrl.key]
        const family =
            typeof selectedFamily === 'string' && selectedFamily.trim().length > 0
                ? selectedFamily.trim()
                : ctrl.defaultFamily
        families.add(family)
    }
    return [...families]
}

// ── Metadata ────────────────────────────────────────────────────────────

interface FaceDef {
    type: 'face'
    name: string
    controls: ControlMap
    resolvedControls: ResolvedFaceControl[]
    description?: string
    author?: string
    designBasis?: DesignBasis
    circular?: boolean
    audio?: boolean
    media?: boolean
    net?: boolean
    network?: string[]
    lighting?: boolean
    presets?: FacePresetDef[]
}

function storeFaceMetadata(def: FaceDef): void {
    // Store in the same global as effects — the build script discriminates
    // by `type: 'face'` vs `type: 'canvas'` / `type: 'webgl'`.
    const g = globalThis as Record<string, unknown>
    const defs = (g.__hypercolorEffectDefs__ as unknown[]) ?? []
    defs.push(def)
    g.__hypercolorEffectDefs__ = defs
}

// ── Runtime ─────────────────────────────────────────────────────────────

/** Pick the setup for a shape: exact variant first, then the base. */
function resolveVariantSetup(
    variants: FaceVariants | undefined,
    shape: import('./context').FaceDisplayShape,
    base: FaceSetupFn,
): FaceSetupFn {
    return variants?.[shape] ?? base
}

function createFaceContext(
    container: HTMLDivElement,
    canvas: HTMLCanvasElement,
    designBasis: DesignBasis,
    circular: boolean,
): FaceContext {
    const width = container.clientWidth || designBasis.width
    const height = container.clientHeight || designBasis.height
    const dpr = typeof devicePixelRatio !== 'undefined' ? devicePixelRatio : 1
    const display = resolveDisplayInfo(width, height, circular)
    // min(width, height) basis: a 960x160 strip scales type to the strip
    // height instead of shrinking the whole face to a postage stamp.
    const scale = Math.min(width, height) / Math.min(designBasis.width, designBasis.height)

    container.style.position = 'relative'
    container.style.background = 'transparent'
    container.style.display = 'flex'
    container.style.alignItems = 'center'
    container.style.justifyContent = 'center'
    container.style.overflow = 'hidden'
    canvas.style.position = 'absolute'
    canvas.style.inset = '0'
    canvas.style.width = '100%'
    canvas.style.height = '100%'
    canvas.style.pointerEvents = 'none'
    canvas.style.zIndex = '2'

    // Size canvas to match container at device pixel ratio
    canvas.width = width * dpr
    canvas.height = height * dpr
    const ctx2d = canvas.getContext('2d')
    if (!ctx2d) throw new Error('Failed to create canvas 2D context for face')
    ctx2d.scale(dpr, dpr)

    return {
        canvas,
        circular: display.circular,
        container,
        ctx: ctx2d,
        display,
        dpr,
        height,
        scale,
        width,
    }
}

// ── Font Loading ────────────────────────────────────────────────────────

/** Google Fonts CSS URL for a given family list. */
function googleFontsUrl(families: Iterable<string>): string {
    const query = [...families]
        .map((family) => `family=${encodeURIComponent(family).replace(/%20/g, '+')}:wght@400;500;600;700`)
        .join('&')
    return `https://fonts.googleapis.com/css2?${query}&display=swap`
}

const loadedFaceFonts = new Set<string>()

function shouldLoadRemoteFaceFonts(): boolean {
    return !(
        typeof globalThis === 'object' &&
        globalThis !== null &&
        Boolean((globalThis as Record<string, unknown>).__hypercolorCaptureMode)
    )
}

function shouldUseHostDrivenFaceLoop(): boolean {
    return (
        typeof globalThis === 'object' &&
        globalThis !== null &&
        Boolean((globalThis as Record<string, unknown>).__hypercolorCaptureMode) &&
        Boolean((globalThis as Record<string, unknown>).__hypercolorHostDrivenAnimation)
    )
}

/**
 * Load only the currently selected face fonts instead of the whole picker menu.
 */
async function loadFaceFonts(
    fontControls: ResolvedFaceFontControl[],
    controlValues: Record<string, unknown>,
): Promise<void> {
    if (!shouldLoadRemoteFaceFonts()) return

    const families = resolveFaceFontFamilies(fontControls, controlValues).filter(
        (family) => family.length > 0 && !loadedFaceFonts.has(family),
    )
    if (families.length === 0) return

    const pendingLoads: Promise<unknown>[] = []
    for (const family of families) {
        loadedFaceFonts.add(family)
        const link = document.createElement('link')
        link.rel = 'stylesheet'
        link.href = googleFontsUrl([family])
        document.head.appendChild(link)
        if (typeof document.fonts?.load === 'function') {
            pendingLoads.push(document.fonts.load(`16px "${family}"`))
        }
    }

    if (typeof document.fonts?.load === 'function') {
        await Promise.allSettled(pendingLoads)
    }
}

function startFaceLoop(
    ctx: FaceContext,
    setupFn: FaceSetupFn,
    resolvedControls: ResolvedFaceControl[],
    fontControls: ResolvedFaceFontControl[],
): void {
    const updateFn = setupFn(ctx)
    const sensorAccessor = buildSensorAccessor()
    const audioAccessor = buildAudioAccessor()
    const dataSources = buildFaceDataSources()

    const renderAt = (time: number): void => {
        ctx.ctx.clearRect(0, 0, ctx.width, ctx.height)
        const controls = resolveControlValues(resolvedControls)
        void loadFaceFonts(fontControls, controls)
        updateFn(time, controls, sensorAccessor, audioAccessor, dataSources)
    }

    const host = window as Window & { __hypercolorRenderHostFrame?: () => void }
    host.__hypercolorRenderHostFrame = () => {
        const time =
            window.performance && typeof window.performance.now === 'function'
                ? window.performance.now() * 0.001
                : Date.now() * 0.001
        renderAt(hostFrameTimeSeconds(time))
    }

    if (shouldUseHostDrivenFaceLoop()) {
        host.__hypercolorRenderHostFrame()
        return
    }

    function tick(timestamp: number): void {
        renderAt(hostFrameTimeSeconds(timestamp / 1000))
        requestAnimationFrame(tick)
    }

    requestAnimationFrame(tick)
}

// ── Public API ──────────────────────────────────────────────────────────

/**
 * Define a display face.
 *
 * ```typescript
 * export default face('My Face', controls, options, setupFn)
 * ```
 *
 * The setup function receives a `FaceContext` with a DOM container and
 * canvas overlay. It returns an update function called every frame with
 * the current time, resolved controls, and a sensor accessor.
 */
export function face(name: string, controls: ControlMap, options: FaceOptions, setupFn: FaceSetupFn): void {
    const resolved = resolveFaceControls(controls)
    const fontControls = resolveFaceFontControls(resolved)
    const designBasis = options.designBasis ?? { height: 480, width: 480 }
    const circular = options.circular ?? false

    // Build-time metadata extraction — bail before any DOM access
    if (typeof globalThis !== 'undefined' && (globalThis as Record<string, unknown>).__HYPERCOLOR_METADATA_ONLY__) {
        storeFaceMetadata({
            audio: options.audio ?? false,
            author: options.author,
            circular,
            controls,
            description: options.description,
            designBasis,
            lighting: options.lighting ?? false,
            media: options.media ?? false,
            name,
            net: options.net ?? false,
            network: options.network,
            presets: options.presets,
            resolvedControls: resolved,
            type: 'face',
        })
        return
    }

    // Runtime initialization
    async function init(): Promise<void> {
        const container = document.getElementById('faceContainer') as HTMLDivElement | null
        const canvas = document.getElementById('faceCanvas') as HTMLCanvasElement | null

        if (!container || !canvas) {
            console.error('[face] Missing #faceContainer or #faceCanvas in DOM')
            return
        }

        document.documentElement.style.background = 'transparent'
        document.body.style.background = 'transparent'

        // Load fonts before first render so text doesn't flash fallbacks
        const initialControls = resolveControlValues(resolved)
        await loadFaceFonts(fontControls, initialControls)

        const ctx = createFaceContext(container, canvas, designBasis, circular)
        // Mask follows device truth, so any face lands clean on a round LCD.
        if (ctx.display.circular) {
            container.style.clipPath = 'circle(50%)'
        }
        const setup = resolveVariantSetup(options.variants, ctx.display.shape, setupFn)
        startFaceLoop(ctx, setup, resolved, fontControls)
    }

    let started = false
    const start = () => {
        if (started) return
        const container = document.getElementById('faceContainer')
        const canvas = document.getElementById('faceCanvas')
        if (!container || !canvas) return
        started = true
        void init()
    }

    // Inline face bundles are emitted after the container markup, so try to
    // start immediately. Some headless embedders lag or skip DOMContentLoaded.
    start()
    if (!started) {
        if (document.readyState === 'complete' || document.readyState === 'interactive') {
            start()
        } else {
            window.addEventListener('DOMContentLoaded', start, { once: true })
        }
    }
}

export const __testing = {
    resolveFaceControls,
    resolveFaceFontControls,
    resolveFaceFontFamilies,
    resolveVariantSetup,
    shouldLoadRemoteFaceFonts,
    shouldUseHostDrivenFaceLoop,
    startFaceLoop,
}
