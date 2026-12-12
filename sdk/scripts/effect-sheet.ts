#!/usr/bin/env bun
/**
 * Contact sheets for input-reactive effects.
 *
 * Loads a built effect in headless Chromium with a scripted `window.engine`
 * (a fixed 60 Hz clock, keys, touches, clicks, device buttons), samples the
 * canvas at the times a scenario names, and writes one PNG. Each sampled
 * moment is a column of three tiles:
 *
 *   1. the raw canvas on black, which is what the compositor receives
 *   2. the canvas blended over a stand-in base layer
 *   3. the canvas sampled down to an LED grid and drawn back at tile size
 *
 * The third tile is the one to judge. A scoped layer renders into the frame
 * of its own outputs, so `--device` picks that frame's aspect and LED grid:
 * a look that holds at 640x480 can alias to mud on a 22x6 keyboard.
 *
 *   bun scripts/effect-sheet.ts fracture
 *   bun scripts/effect-sheet.ts fracture --device huntsman --set shards=4
 *   bun scripts/effect-sheet.ts interference --device lightpad --pattern press
 *   bun scripts/effect-sheet.ts overdrive --scenario my-scenario.json -o out.png
 *
 * Build the effect first (`just effect-build <name>`). Sheets land in
 * effects/screenshots/drafts/sheets/ unless `-o` says otherwise.
 *
 * A scenario file is JSON:
 *
 *   { "duration": 3, "samples": [0.1, 0.5, 1.0], "controls": { "reach": 40 },
 *     "blend": "screen", "width": 640, "height": 480,
 *     "leds": [{ "cols": 40, "rows": 30, "rect": [0, 0, 1, 1] }],
 *     "events": [
 *       { "t": 0.05, "key": "f", "dur": 0.1 },
 *       { "t": 0.4, "key": "j", "at": [0.4, 0.5] },
 *       { "t": 0.8, "touch": [0.3, 0.7], "to": [0.7, 0.3], "dur": 0.9, "pressure": 0.8 },
 *       { "t": 1.5, "click": [0.5, 0.5], "dur": 0.1 },
 *       { "t": 2.0, "button": "play" } ] }
 *
 * A key with `at` also arrives as a touch contact under the key, the way a
 * keyboard that declares a key matrix reports it; `"at": null` is such a key
 * on a keyboard outside the layer. `"cover": <seconds>` writes that single
 * frame at full size and no sheet.
 */

import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'

const SDK_ROOT = resolve(import.meta.dirname, '..')
const EFFECTS_OUT = resolve(SDK_ROOT, '..', 'effects', 'hypercolor')
const SHEETS_OUT = resolve(SDK_ROOT, '..', 'effects', 'screenshots', 'drafts', 'sheets')

type Point = [number, number]
/** A rectangle inside the frame, as [x, y, width, height] in 0..1. */
type Rect = [number, number, number, number]

/** One LED surface: a grid of `cols` by `rows` covering `rect` of the frame. */
interface LedSurface {
    cols: number
    rows: number
    rect: Rect
}

interface KeyEvent {
    t: number
    key: string
    dur?: number
    at?: Point | null
}
interface TouchEvent {
    t: number
    touch: Point
    to?: Point
    dur?: number
    pressure?: number
    id?: number
    device?: string
}
interface ClickEvent {
    t: number
    click: Point
    dur?: number
}
interface ButtonEvent {
    t: number
    button: string
}
type ScenarioEvent = KeyEvent | TouchEvent | ClickEvent | ButtonEvent

interface Scenario {
    duration: number
    samples: number[]
    events: ScenarioEvent[]
    controls?: Record<string, string | number | boolean>
    blend?: 'screen' | 'multiply' | 'lighter'
    width?: number
    height?: number
    leds?: LedSurface[]
    perRow?: number
    cover?: number
}

/** The frame a layer scoped to one device renders into, and the LEDs that sample it. */
interface DeviceFrame {
    width: number
    height: number
    leds: LedSurface[]
    /** Key grid of a keyboard that reports each press as a touch under the key. */
    keys?: { cols: number; rows: number }
}

const FULL: Rect = [0, 0, 1, 1]

const DEVICES: Record<string, DeviceFrame> = {
    huntsman: { height: 214, keys: { cols: 22, rows: 6 }, leds: [{ cols: 22, rect: FULL, rows: 6 }], width: 640 },
    k70: { height: 182, keys: { cols: 21, rows: 6 }, leds: [{ cols: 21, rect: FULL, rows: 6 }], width: 640 },
    lightpad: { height: 640, leds: [{ cols: 15, rect: FULL, rows: 15 }], width: 640 },
    lumi: { height: 184, leds: [{ cols: 24, rect: FULL, rows: 1 }], width: 640 },
    // Pads first, then the two button rows, scene launch, touch strip, transport.
    push2: {
        height: 618,
        leds: [
            { cols: 8, rect: [0.194, 0.392, 0.692, 0.608], rows: 8 },
            { cols: 8, rect: [0.194, 0.0205, 0.686, 0.0667], rows: 1 },
            { cols: 8, rect: [0.194, 0.308, 0.686, 0.067], rows: 1 },
            { cols: 1, rect: [0.902, 0.392, 0.098, 0.608], rows: 8 },
            { cols: 1, rect: [0.049, 0.392, 0.098, 0.608], rows: 31 },
            { cols: 1, rect: [0, 0, 0.107, 0.98], rows: 4 },
        ],
        width: 640,
    },
}

const KEY_ROWS = ['`1234567890-=', 'qwertyuiop[]', "asdfghjkl;'", 'zxcvbnm,./']

/** Stock input patterns. Positions are relative to the device's first LED surface. */
function pattern(name: string, device: DeviceFrame | null): Pick<Scenario, 'duration' | 'samples' | 'events'> | null {
    const [px, py, pw, ph] = device?.leds[0].rect ?? FULL
    const pad = (x: number, y: number): Point => [px + x * pw, py + y * ph]
    const key = (name: string, t: number, dur = 0.09): KeyEvent => {
        const event: KeyEvent = { dur, key: name, t }
        const grid = device?.keys
        const row = KEY_ROWS.findIndex((keys) => keys.includes(name))
        if (grid && row !== -1) {
            event.at = [(1.5 + KEY_ROWS[row].indexOf(name) + row * 0.4) / grid.cols, (1.5 + row) / grid.rows]
        }
        return event
    }
    switch (name) {
        case 'typing':
            return {
                duration: 3.0,
                events: [...'thequickbrownfoxjumps'].map((letter, index) => key(letter, 0.05 + index * 0.11)),
                samples: [0.1, 0.3, 0.55, 0.8, 1.05, 1.3, 1.6, 1.9, 2.2, 2.5, 2.75, 2.95],
            }
        case 'wasd':
            return {
                duration: 3.0,
                events: [
                    key('w', 0.05, 1.6),
                    key('d', 0.5, 1.4),
                    key('k', 1.0, 0.1),
                    key('l', 1.3, 0.8),
                    key('a', 1.8, 0.6),
                ],
                samples: [0.1, 0.4, 0.7, 1.0, 1.3, 1.6, 1.9, 2.2, 2.5, 2.8],
            }
        case 'keys':
            return {
                duration: 3.0,
                events: [key('f', 0.05), key('j', 1.05), key('p', 2.0)],
                samples: [0.08, 0.2, 0.4, 0.7, 1.0, 1.15, 1.4, 1.8, 2.2, 2.6],
            }
        case 'pads':
            return {
                duration: 3.0,
                events: [
                    { dur: 0.12, pressure: 0.9, t: 0.05, touch: pad(0.19, 0.81) },
                    { dur: 0.1, pressure: 0.5, t: 0.3, touch: pad(0.44, 0.81) },
                    { dur: 0.12, pressure: 0.9, t: 0.55, touch: pad(0.19, 0.81) },
                    { dur: 0.5, pressure: 0.8, t: 0.8, touch: pad(0.69, 0.56) },
                    { dur: 0.12, pressure: 1, t: 1.05, touch: pad(0.19, 0.81) },
                    { dur: 0.1, pressure: 0.6, t: 1.3, touch: pad(0.44, 0.81) },
                    { dur: 0.9, pressure: 0.7, t: 1.55, touch: pad(0.31, 0.31) },
                    { dur: 0.1, pressure: 0.4, t: 1.8, touch: pad(0.81, 0.19) },
                    { dur: 0.12, pressure: 0.9, t: 2.05, touch: pad(0.19, 0.81) },
                ],
                samples: [0.08, 0.2, 0.4, 0.6, 0.85, 1.1, 1.4, 1.7, 2.0, 2.3, 2.6, 2.9],
            }
        case 'press':
            return {
                duration: 3.2,
                events: [
                    { dur: 2.2, pressure: 0.8, t: 0.05, touch: pad(0.3, 0.6) },
                    { dur: 1.6, id: 7, pressure: 0.6, t: 0.8, to: pad(0.6, 0.7), touch: pad(0.72, 0.35) },
                    { dur: 0.1, id: 9, pressure: 0.9, t: 1.9, touch: pad(0.5, 0.15) },
                ],
                samples: [0.08, 0.3, 0.6, 0.9, 1.2, 1.5, 1.8, 2.1, 2.4, 2.7, 3.0, 3.15],
            }
        case 'tap':
            return {
                duration: 2.0,
                events: [{ dur: 0.1, pressure: 0.8, t: 0.05, touch: pad(0.4, 0.55) }],
                samples: [0.08, 0.15, 0.25, 0.4, 0.6, 0.8, 1.0, 1.3, 1.6, 1.9],
            }
        case 'mixed':
            return {
                duration: 3.2,
                events: [
                    key('f', 0.02),
                    key('j', 0.45),
                    key('a', 0.7),
                    key('p', 0.82),
                    { dur: 0.9, pressure: 0.8, t: 1.0, to: pad(0.7, 0.35), touch: pad(0.3, 0.7) },
                    { dur: 0.5, id: 77, pressure: 0.5, t: 1.3, touch: pad(0.75, 0.75) },
                    { click: [0.5, 0.5], dur: 0.1, t: 2.05 },
                    key('w', 2.2, 0.8),
                    key('d', 2.35, 0.6),
                    key('g', 2.6),
                    key('h', 2.7),
                    key('k', 2.8),
                ],
                samples: [0.05, 0.25, 0.5, 0.8, 1.1, 1.4, 1.7, 2.0, 2.3, 2.6, 2.9, 3.15],
            }
        default:
            return null
    }
}

const PATTERNS = ['mixed', 'typing', 'wasd', 'keys', 'pads', 'press', 'tap']

/**
 * Runs inside the page, before the effect's own script. It is serialized
 * with `toString`, so it can only use what it is handed and the DOM.
 */
function driver(scenario: Scenario): void {
    const page = window as any
    page.__hypercolorCaptureMode = true
    const report = (message: string): void => {
        fetch('/error', { body: message, method: 'POST' })
    }
    window.addEventListener('error', (event) => report(`${event.message} (${event.filename}:${event.lineno})`))
    window.addEventListener('unhandledrejection', (event) => report(String(event.reason)))

    // A WebGL canvas clears itself after presenting unless asked to keep its pixels.
    const getContext = HTMLCanvasElement.prototype.getContext
    HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement, type: string, attrs?: any) {
        const merged = /webgl/.test(type) ? { ...(attrs || {}), preserveDrawingBuffer: true } : attrs
        return (getContext as any).call(this, type, merged)
    } as any
    for (const [name, value] of Object.entries(scenario.controls ?? {})) page[name] = value

    const W = scenario.width ?? 640
    const H = scenario.height ?? 480
    const STEP = 1 / 60
    const engine: any = {
        deviceButtons: { buttons: {}, events: [], held: [] },
        height: H,
        inputAvailability: { declared: true, degraded: false, fresh: true, healthy: true, routed: true },
        inputDropped: 0,
        keyboard: { events: [], keys: {}, recent: [] },
        mouse: {
            available: false,
            buttons: {},
            down: false,
            events: [],
            mode: 'none',
            nx: 0.5,
            ny: 0.5,
            scroll: { line120X: 0, line120Y: 0, pixelX: 0, pixelY: 0 },
            velocity: 0,
            x: 0,
            y: 0,
        },
        time: 0,
        touch: { down: false, events: [], touches: [] },
        width: W,
    }
    page.engine = engine

    const TILE_W = 320
    const TILE_H = Math.round((TILE_W * H) / W)
    const LABEL = 18
    const samples = scenario.samples
    const perRow = Math.min(samples.length, scenario.perRow ?? 6)
    const bands = Math.ceil(samples.length / perRow)
    const sheet = document.createElement('canvas')
    sheet.width = perRow * TILE_W
    sheet.height = bands * (TILE_H * 3 + LABEL)
    const sheetCtx = sheet.getContext('2d') as CanvasRenderingContext2D
    sheetCtx.fillStyle = '#111'
    sheetCtx.fillRect(0, 0, sheet.width, sheet.height)
    const grid = document.createElement('canvas')
    const gridCtx = grid.getContext('2d') as CanvasRenderingContext2D

    let seq = 1
    // A few idle frames first, so the effect's own setup has run.
    let frame = -12
    let nextSample = 0
    let previous = -1
    let done = false
    const effectCanvas = (): HTMLCanvasElement => document.getElementById('exCanvas') as HTMLCanvasElement
    const send = (canvas: HTMLCanvasElement): void => {
        done = true
        canvas.toBlob((blob) => {
            fetch('/sheet', { body: blob, method: 'POST' })
        }, 'image/png')
    }
    const canvasPoint = (nx: number, ny: number) => ({ nx, ny, x: nx * (W - 1) + 0.5, y: ny * (H - 1) + 0.5 })

    function capture(time: number): void {
        const source = effectCanvas()
        const x = (nextSample % perRow) * TILE_W
        const y = Math.floor(nextSample / perRow) * (TILE_H * 3 + LABEL)
        sheetCtx.fillStyle = '#111'
        sheetCtx.fillRect(x, y, TILE_W, LABEL)
        sheetCtx.fillStyle = '#9af'
        sheetCtx.font = '12px monospace'
        sheetCtx.fillText(`t=${time.toFixed(2)}s`, x + 6, y + 13)

        // Raw, on black: what the compositor receives.
        sheetCtx.fillStyle = '#000'
        sheetCtx.fillRect(x, y + LABEL, TILE_W, TILE_H)
        sheetCtx.drawImage(source, x, y + LABEL, TILE_W, TILE_H)

        // Blended over a stand-in base layer.
        const blendY = y + LABEL + TILE_H
        const gradient = sheetCtx.createLinearGradient(x, blendY, x + TILE_W, blendY + TILE_H)
        gradient.addColorStop(0, '#5a0a8a')
        gradient.addColorStop(0.5, '#0a6a7a')
        gradient.addColorStop(1, '#8a1a4a')
        sheetCtx.fillStyle = gradient
        sheetCtx.fillRect(x, blendY, TILE_W, TILE_H)
        sheetCtx.save()
        sheetCtx.beginPath()
        sheetCtx.rect(x, blendY, TILE_W, TILE_H)
        sheetCtx.clip()
        sheetCtx.globalCompositeOperation = scenario.blend ?? 'screen'
        sheetCtx.drawImage(source, x, blendY, TILE_W, TILE_H)
        sheetCtx.restore()

        // LED view: each surface sampled down to its own grid and drawn
        // back where it sits in the frame.
        const ledY = blendY + TILE_H
        sheetCtx.fillStyle = '#000'
        sheetCtx.fillRect(x, ledY, TILE_W, TILE_H)
        for (const surface of scenario.leds ?? [{ cols: 40, rect: [0, 0, 1, 1], rows: 30 }]) {
            const [rx, ry, rw, rh] = surface.rect
            grid.width = surface.cols
            grid.height = surface.rows
            gridCtx.imageSmoothingEnabled = true
            gridCtx.imageSmoothingQuality = 'high'
            gridCtx.fillStyle = '#000'
            gridCtx.fillRect(0, 0, grid.width, grid.height)
            gridCtx.drawImage(
                source,
                rx * source.width,
                ry * source.height,
                rw * source.width,
                rh * source.height,
                0,
                0,
                grid.width,
                grid.height,
            )
            sheetCtx.imageSmoothingEnabled = false
            sheetCtx.drawImage(grid, x + rx * TILE_W, ledY + ry * TILE_H, rw * TILE_W, rh * TILE_H)
            sheetCtx.imageSmoothingEnabled = true
        }
        sheetCtx.strokeStyle = '#333'
        sheetCtx.strokeRect(x + 0.5, y + 0.5, TILE_W - 1, TILE_H * 3 + LABEL - 1)
        nextSample++
    }

    function tick(): void {
        if (done) return
        requestAnimationFrame(tick)
        if (frame < 0) {
            frame++
            return
        }
        // The canvas now holds the frame rendered at `previous`.
        if (scenario.cover !== undefined) {
            if (previous >= scenario.cover - 1e-6) {
                const flat = document.createElement('canvas')
                flat.width = W
                flat.height = H
                const flatCtx = flat.getContext('2d') as CanvasRenderingContext2D
                flatCtx.fillStyle = '#000'
                flatCtx.fillRect(0, 0, W, H)
                flatCtx.drawImage(effectCanvas(), 0, 0, W, H)
                send(flat)
                return
            }
        } else {
            while (nextSample < samples.length && previous >= samples[nextSample] - 1e-6) capture(previous)
            if (nextSample >= samples.length || previous > scenario.duration) {
                send(sheet)
                return
            }
        }

        const time = frame * STEP
        frame++
        const keyEvents: object[] = []
        const pressed: string[] = []
        const touchEvents: object[] = []
        const mouseEvents: object[] = []
        const buttonEvents: object[] = []
        const keys: Record<string, boolean> = {}
        const touches: object[] = []
        let mouseDown = false
        let mouseAt: [number, number] | null = null
        const crossed = (at: number): boolean => at > previous && at <= time
        for (const [index, event] of (scenario.events as any[]).entries()) {
            const end = event.t + (event.dur ?? 0.08)
            const live = time >= event.t && time < end
            const stamp = { atMs: time * 1000, repeatCount: 1 }
            if (event.key !== undefined) {
                const code = /^[a-z]$/.test(event.key) ? `Key${event.key.toUpperCase()}` : event.key
                const base = { ...stamp, key: event.key, kind: 'key', physicalCode: code, source: 'kb0' }
                if (crossed(event.t)) {
                    keyEvents.push({ ...base, seq: seq++, state: 'pressed' })
                    pressed.push(event.key)
                }
                if (crossed(end)) keyEvents.push({ ...base, seq: seq++, state: 'released' })
                if (live) {
                    keys[event.key] = true
                    keys[code] = true
                }
                if (event.at !== undefined) {
                    const contact = {
                        canvas: event.at ? canvasPoint(event.at[0], event.at[1]) : null,
                        contact: 1000 + index,
                        device: 'kbd0',
                        pressure: 1,
                        x: event.at ? event.at[0] : 0,
                        y: event.at ? event.at[1] : 0,
                    }
                    const touch = { ...contact, ...stamp, kind: 'touch', physicalCode: code, source: 'kbd0' }
                    if (crossed(event.t)) touchEvents.push({ ...touch, phase: 'began', seq: seq++ })
                    if (crossed(end)) touchEvents.push({ ...touch, phase: 'ended', seq: seq++ })
                    if (live) touches.push(contact)
                }
            } else if (event.touch) {
                const to = event.to ?? event.touch
                const along = Math.max(0, Math.min(1, (time - event.t) / Math.max(1e-6, end - event.t)))
                const nx = event.touch[0] + (to[0] - event.touch[0]) * along
                const ny = event.touch[1] + (to[1] - event.touch[1]) * along
                const device = event.device ?? 'pad0'
                const contact = {
                    canvas: canvasPoint(nx, ny),
                    contact: event.id ?? index,
                    device,
                    pressure: event.pressure ?? 0.7,
                    x: nx,
                    y: ny,
                }
                const touch = { ...contact, ...stamp, kind: 'touch', source: device }
                if (crossed(event.t)) {
                    const canvas = canvasPoint(event.touch[0], event.touch[1])
                    touchEvents.push({ ...touch, canvas, phase: 'began', seq: seq++ })
                }
                if (crossed(end))
                    touchEvents.push({ ...touch, canvas: canvasPoint(to[0], to[1]), phase: 'ended', seq: seq++ })
                if (live) touches.push(contact)
            } else if (event.click) {
                if (time >= event.t) mouseAt = event.click
                const base = { ...stamp, button: 'left', kind: 'button', source: 'mouse0' }
                if (crossed(event.t)) mouseEvents.push({ ...base, seq: seq++, state: 'pressed' })
                if (crossed(end)) mouseEvents.push({ ...base, seq: seq++, state: 'released' })
                if (live) mouseDown = true
            } else if (event.button && crossed(event.t)) {
                buttonEvents.push({
                    ...stamp,
                    button: event.button,
                    device: 'pad0',
                    kind: 'device_button',
                    seq: seq++,
                    source: 'pad0',
                    state: 'pressed',
                })
            }
        }
        engine.time = time
        engine.keyboard = { events: keyEvents, keys, recent: pressed }
        engine.touch = { down: touches.length > 0, events: touchEvents, touches }
        engine.deviceButtons = { buttons: {}, events: buttonEvents, held: [] }
        engine.mouse = {
            ...engine.mouse,
            available: mouseAt !== null,
            buttons: mouseDown ? { left: true } : {},
            down: mouseDown,
            events: mouseEvents,
            mode: mouseAt ? 'absolute' : 'none',
            nx: mouseAt ? mouseAt[0] : 0.5,
            ny: mouseAt ? mouseAt[1] : 0.5,
        }
        previous = time
    }
    requestAnimationFrame(tick)
}

interface CliOptions {
    effect: string
    device: string | null
    pattern: string
    scenarioPath: string | null
    controls: Record<string, string | number | boolean>
    blend: Scenario['blend'] | null
    cover: number | null
    out: string | null
    browser: string | null
}

function usage(): never {
    console.error(`usage: bun scripts/effect-sheet.ts <effect | built.html> [options]

  --device <name>      render into one device's frame: ${Object.keys(DEVICES).join(', ')}
  --pattern <name>     stock input: ${PATTERNS.join(', ')} (default mixed)
  --scenario <file>    a scenario file, in place of --pattern
  --set name=value     an effect control, repeatable
  --blend <mode>       screen (default), multiply, or lighter, for the second row
  --cover <seconds>    write that one frame at full size, and no sheet
  -o, --out <file>     output PNG
  --browser <path>     Chromium binary (or HYPERCOLOR_SHEET_BROWSER)`)
    process.exit(2)
}

function parseValue(raw: string): string | number | boolean {
    if (raw === 'true') return true
    if (raw === 'false') return false
    return raw !== '' && Number.isFinite(Number(raw)) ? Number(raw) : raw
}

function parseArgs(argv: string[]): CliOptions {
    const options: CliOptions = {
        blend: null,
        browser: process.env.HYPERCOLOR_SHEET_BROWSER ?? null,
        controls: {},
        cover: null,
        device: null,
        effect: '',
        out: null,
        pattern: 'mixed',
        scenarioPath: null,
    }
    for (let index = 0; index < argv.length; index++) {
        const arg = argv[index]
        const value = (): string => argv[++index] ?? usage()
        if (arg === '--device') options.device = value()
        else if (arg === '--pattern') options.pattern = value()
        else if (arg === '--scenario') options.scenarioPath = value()
        else if (arg === '--blend') options.blend = value() as Scenario['blend']
        else if (arg === '--cover') options.cover = Number(value())
        else if (arg === '-o' || arg === '--out') options.out = value()
        else if (arg === '--browser') options.browser = value()
        else if (arg === '--set') {
            const pair = value()
            const split = pair.indexOf('=')
            if (split < 1) usage()
            options.controls[pair.slice(0, split)] = parseValue(pair.slice(split + 1))
        } else if (arg.startsWith('-') || options.effect) usage()
        else options.effect = arg
    }
    if (!options.effect) usage()
    return options
}

/** A Chromium to run: one that was named, one on PATH, or one a browser tool already downloaded. */
function findBrowser(named: string | null): string {
    if (named) return named
    for (const name of ['chromium', 'chromium-browser', 'google-chrome-stable', 'google-chrome', 'chrome']) {
        const found = Bun.which(name)
        if (found) return found
    }
    const caches: [string, string[]][] = [
        [join(homedir(), '.cache', 'ms-playwright'), ['chrome-linux64/chrome', 'chrome-linux/chrome']],
        [join(homedir(), '.agent-browser', 'browsers'), ['chrome']],
    ]
    for (const [root, binaries] of caches) {
        if (!existsSync(root)) continue
        for (const entry of readdirSync(root).sort().reverse()) {
            if (!/^chrom(e|ium)-/.test(entry)) continue
            for (const binary of binaries) {
                const candidate = join(root, entry, binary)
                if (existsSync(candidate)) return candidate
            }
        }
    }
    console.error('No Chromium found. Install one, or pass --browser <path> or set HYPERCOLOR_SHEET_BROWSER.')
    process.exit(1)
}

const options = parseArgs(process.argv.slice(2))
const htmlPath = options.effect.endsWith('.html')
    ? resolve(options.effect)
    : join(EFFECTS_OUT, `${options.effect}.html`)
if (!existsSync(htmlPath)) {
    console.error(`No built effect at ${htmlPath}. Run \`just effect-build ${options.effect}\` first.`)
    process.exit(1)
}
const device = options.device ? DEVICES[options.device] : null
if (options.device && !device) {
    console.error(`Unknown device "${options.device}". Known: ${Object.keys(DEVICES).join(', ')}`)
    process.exit(1)
}

let scenario: Scenario
if (options.scenarioPath) {
    scenario = JSON.parse(readFileSync(options.scenarioPath, 'utf8')) as Scenario
} else {
    const stock = pattern(options.pattern, device)
    if (!stock) {
        console.error(`Unknown pattern "${options.pattern}". Known: ${PATTERNS.join(', ')}`)
        process.exit(1)
    }
    scenario = stock
}
if (device) scenario = { ...scenario, height: device.height, leds: device.leds, width: device.width }
scenario.controls = { ...scenario.controls, ...options.controls }
if (options.blend) scenario.blend = options.blend
if (options.cover !== null) scenario.cover = options.cover

const slug = options.effect.endsWith('.html')
    ? (options.effect.split('/').pop() ?? '').replace(/\.html$/, '')
    : options.effect
const label = [
    slug,
    options.device,
    options.scenarioPath ? 'scenario' : options.pattern,
    scenario.cover !== undefined && 'cover',
]
const outPath = resolve(options.out ?? join(SHEETS_OUT, `${label.filter(Boolean).join('-')}.png`))
mkdirSync(dirname(outPath), { recursive: true })

const inject = `<script>(${driver.toString()})(${JSON.stringify(scenario)})</script>`
const html = readFileSync(htmlPath, 'utf8')
if (!/<body[^>]*>/.test(html)) {
    console.error(`${htmlPath} has no <body> tag to inject the input driver into.`)
    process.exit(1)
}
const page = html.replace(/<body([^>]*)>/, (body) => `${body}\n${inject}`)

const pageErrors: string[] = []
let finish: (ok: boolean) => void = () => {}
const finished = new Promise<boolean>((done) => {
    finish = done
})
const server = Bun.serve({
    async fetch(request) {
        const { pathname } = new URL(request.url)
        if (request.method === 'POST' && pathname === '/sheet') {
            writeFileSync(outPath, Buffer.from(await request.arrayBuffer()))
            finish(true)
            return new Response('ok')
        }
        if (request.method === 'POST' && pathname === '/error') {
            pageErrors.push(await request.text())
            return new Response('ok')
        }
        return new Response(page, { headers: { 'content-type': 'text/html' } })
    },
    hostname: '127.0.0.1',
    port: 0,
})

const profile = mkdtempSync(join(tmpdir(), 'effect-sheet-'))
const browser = Bun.spawn(
    [
        findBrowser(options.browser),
        '--headless=new',
        '--no-first-run',
        '--no-default-browser-check',
        '--disable-extensions',
        '--hide-scrollbars',
        '--mute-audio',
        // Headless Chromium has no GPU by default; WebGL effects need the software one.
        '--enable-unsafe-swiftshader',
        '--ignore-gpu-blocklist',
        `--user-data-dir=${profile}`,
        `--window-size=${scenario.width ?? 640},${scenario.height ?? 480}`,
        `http://127.0.0.1:${server.port}/`,
    ],
    { stderr: 'ignore', stdout: 'ignore' },
)

const deadline = ((scenario.cover ?? scenario.duration) + 25) * 1000
const ok = await Promise.race([
    finished,
    new Promise<boolean>((done) => setTimeout(() => done(false), deadline)),
    browser.exited.then(() => false),
])
browser.kill()
await browser.exited
server.stop(true)
rmSync(profile, { force: true, recursive: true })

for (const error of pageErrors) console.error(`page error: ${error}`)
if (!ok) {
    console.error('The effect never finished the scenario: the page threw, the browser exited, or it timed out.')
    process.exit(1)
}
console.log(`wrote ${outPath}`)
process.exit(pageErrors.length > 0 ? 1 : 0)
