+++
title = "SDK API reference"
description = "Every export of the hypercolor npm package with its signature, grouped by what you use it for."
weight = 130
template = "page.html"
+++

This page lists everything the `hypercolor` npm package exports. To learn how to write an effect, start with [creating effects](@/effects/creating-effects.md) and come back when you need a signature.

Everything comes from the package root:

```typescript
import { canvas, num, scaleContext } from "hypercolor";
```

Some option types below are marked "not exported". You can pass those objects, but you cannot import the name.

## Defining an effect { #declarative-api }

Call one of these once per `main.ts` and export the result as the default export. The call registers the effect with the build and returns nothing.

### canvas

A 2D canvas effect, described in [TypeScript effects](@/effects/typescript-effects.md).

```typescript
function canvas(
  name: string,
  controls: ControlMap,
  draw: DrawFn | FactoryFn,
  options?: CanvasFnOptions,
): void;

namespace canvas {
  function stateful(
    name: string,
    controls: ControlMap,
    factory: FactoryFn,
    options?: CanvasFnOptions,
  ): void;
}

type DrawFn = (
  ctx: CanvasRenderingContext2D,
  time: number, // seconds
  controls: Record<string, unknown>,
) => void;

type FactoryFn = () => DrawFn;

interface CanvasFnOptions {
  description?: string;
  author?: string;
  category?: string;
  presets?: PresetDef[];
  audio?: boolean; // required if you read sound
  input?: boolean; // required if you read keys, mouse, touches, or device buttons
  screen?: boolean; // required if you read screen colors
  network?: string[]; // sites the effect fetches from, such as "api.weather.gov"
  designBasis?: DesignBasis;
  builtinId?: string; // used by effects that ship with Hypercolor
}

// not exported
interface PresetDef {
  id?: string;
  name: string;
  description?: string;
  controls: Record<string, unknown>;
}
```

`canvas()` calls a function without parameters once and expects it to return the draw function. Any other function is the draw function itself. Prefer `canvas.stateful()` for the first form. TypeScript can then work out the types of the inner function's parameters, which it cannot do with plain `canvas()`.

Effects have no network access. `network` asks for the sites it names, and the effect stays offline until the person running it allows them. [Using the network](@/effects/raw-html.md#using-the-network) has the rules.

`designBasis` does not scale your drawing. To draw in fixed coordinates, call [`scaleContext`](#scaling) in every frame.

### effect

A shader effect, described in [GLSL effects](@/effects/glsl-effects.md).

```typescript
function effect(
  name: string,
  shader: string, // the GLSL source, usually imported from a .glsl file
  controls: ControlMap,
  options?: EffectFnOptions,
): void;

interface EffectFnOptions {
  description?: string;
  author?: string;
  category?: string;
  presets?: PresetDef[];
  audio?: boolean;
  input?: boolean;
  screen?: boolean;
  network?: string[];
  setup?: (ctx: ShaderContext) => void | Promise<void>; // once, after compiling
  frame?: (ctx: ShaderContext, time: number) => void; // before every frame
  vertexShader?: string;
  preserveDrawingBuffer?: boolean;
  builtinId?: string;
}

interface ShaderContext {
  readonly controls: Record<string, unknown>;
  readonly audio: AudioData | null;
  readonly gl: WebGL2RenderingContext;
  readonly program: WebGLProgram;
  readonly width: number;
  readonly height: number;
  registerUniform(name: string, value: UniformValue): void;
  setUniform(name: string, value: UniformValue): void;
}

type UniformValue = number | number[] | Float32Array;
```

### face

A face for a device with a screen, described in [display faces](@/effects/display-faces.md).

```typescript
function face(
  name: string,
  controls: ControlMap,
  options: FaceOptions,
  setup: (ctx: FaceContext) => FaceUpdateFn,
): void;

interface FaceOptions {
  description?: string;
  author?: string;
  presets?: FacePresetDef[];
  designBasis?: DesignBasis; // 480 × 480 unless you set it
  circular?: boolean; // the shape to assume in a plain browser
  audio?: boolean;
  media?: boolean;
  net?: boolean;
  network?: string[]; // sites to fetch from; `net` is the throughput data
  lighting?: boolean;
  variants?: FaceVariants;
}

interface FaceVariants {
  round?: FaceSetupFn;
  square?: FaceSetupFn;
  wide?: FaceSetupFn;
  tall?: FaceSetupFn;
}

// not exported
type FaceSetupFn = (ctx: FaceContext) => FaceUpdateFn;

// not exported
interface FacePresetDef {
  id?: string;
  name: string;
  description?: string;
  controls: Record<string, unknown>;
}
```

The types that `setup` and the update function receive are under [Faces](#faces).

## Controls

[Controls](@/effects/controls.md) explains each type and what your effect receives.

```typescript
type ControlMap = Record<string, ControlMapValue>;

// not exported
type ControlMapValue = ControlSpec | ControlShorthand;

type ControlShorthand =
  | readonly [number, number, number] // slider: min, max, default
  | readonly [number, number, number, number] // the same, plus step
  | readonly string[] // menu
  | boolean // switch
  | number // slider from 0 to 100
  | string; // color if it starts with "#", otherwise a text field
```

### Factories

```typescript
function num(label: string, range: readonly [number, number], defaultValue: number, opts?: NumOptions): ControlSpec<"number">;
function combo(label: string, values: readonly string[], opts?: ComboOptions): ControlSpec<"combobox">;
function paletteControl(label: string, values: readonly string[], opts?: PaletteControlOptions): ControlSpec<"combobox">;
function toggle(label: string, defaultValue: boolean, opts?: ToggleOptions): ControlSpec<"boolean">;
function color(label: string, defaultValue: string, opts?: ColorOptions): ControlSpec<"color">;
function hue(label: string, range: readonly [number, number], defaultValue: number, opts?: HueOptions): ControlSpec<"hue">;
function text(label: string, defaultValue: string, opts?: TextOptions): ControlSpec<"textfield">;
function font(label: string, defaultFamily: string, opts?: FontOptions): ControlSpec<"combobox">;
function sensor(label: string, defaultValue: string, opts?: SensorOptions): ControlSpec<"sensor">;
function rect(label: string, defaultValue: RectValue, opts?: RectOptions): ControlSpec<"rect">;
function asset(label: string, mediaKind?: MediaKind, opts?: AssetOptions): ControlSpec<"asset">;
```

Their options:

```typescript
// not exported
interface NumOptions {
  step?: number;
  normalize?: NormalizeHint;
  tooltip?: string;
  group?: string;
  uniform?: string; // must start with "i"
}

// not exported
interface ComboOptions {
  default?: string; // the first entry unless you set it
  tooltip?: string;
  group?: string;
  uniform?: string;
}

interface PaletteControlOptions extends ComboOptions {}

// not exported. ColorOptions, HueOptions, and TextOptions are the same
interface ToggleOptions {
  tooltip?: string;
  group?: string;
  uniform?: string;
}
type ColorOptions = ToggleOptions;
type HueOptions = ToggleOptions;
type TextOptions = ToggleOptions;

interface FontOptions {
  families?: string[];
  weights?: number[]; // the weights a built face embeds, 400 and 600 unless you set them
  tooltip?: string;
  group?: string;
}

interface SensorOptions {
  tooltip?: string;
  group?: string;
}

interface RectOptions {
  aspectLock?: number; // width divided by height
  preview?: "screen" | "web" | "canvas";
  tooltip?: string;
  group?: string;
}

interface AssetOptions {
  default?: string;
  tooltip?: string;
  group?: string;
}

interface RectValue { x: number; y: number; width: number; height: number } // 0 to 1
type MediaKind = "any" | "image" | "video" | "lottie";

// not exported
type NormalizeHint = "speed" | "percentage" | "none";
```

A factory returns a `ControlSpec`:

```typescript
interface ControlSpec<T extends ControlTypeName = ControlTypeName> {
  readonly __brand: "ControlSpec";
  readonly __type: T;
  readonly label: string;
  readonly defaultValue: unknown;
  readonly tooltip?: string;
  readonly group?: string;
  readonly uniform?: string;
  readonly normalize?: NormalizeHint;
  readonly meta: Readonly<Record<string, unknown>>;
}

// not exported
type ControlTypeName =
  | "number" | "combobox" | "boolean" | "color" | "hue"
  | "textfield" | "sensor" | "rect" | "asset";
```

### Reading values by hand

`canvas()`, `effect()`, and `face()` hand you the current values. You need these only outside of them, for example in a class or a helper module:

```typescript
function getControlValue<T>(propertyName: string, defaultValue: T): T;
function getAllControls<T extends Record<string, unknown>>(controls: T): T; // pass the defaults
function normalizeSpeed(speed: number): number; // 5 becomes 1, never below 0.2
function normalizePercentage(value: number, defaultValue?: number, minValue?: number): number; // 100 becomes 1, never below minValue (0.01)
function comboboxValueToIndex(value: string | number, options: string[], defaultIndex?: number): number;
function boolToInt(value: boolean | number): number; // 0 or 1
```

### Resolved control types

These describe a control after the build has resolved it. Effects rarely need them.

```typescript
interface ControlDefinition {
  id: string;
  type: string;
  label: string;
  default: unknown;
  tooltip?: string;
  [key: string]: unknown;
}

interface NumberControlDefinition extends ControlDefinition { type: "number"; min: number; max: number; default: number; step?: number }
interface BooleanControlDefinition extends ControlDefinition { type: "boolean"; default: boolean | number }
interface ComboboxControlDefinition extends ControlDefinition { type: "combobox"; values: string[]; default: string }
interface HueControlDefinition extends ControlDefinition { type: "hue"; min: number; max: number; default: number }
interface ColorControlDefinition extends ControlDefinition { type: "color"; default: string }
interface TextFieldControlDefinition extends ControlDefinition { type: "textfield"; default: string }
interface AssetControlDefinition extends ControlDefinition { type: "asset"; default: string; mediaKind?: string }
interface RectControlDefinition extends ControlDefinition {
  type: "rect";
  default: { x: number; y: number; width: number; height: number };
  aspectLock?: number;
  preview?: "screen" | "web" | "canvas";
}

type ControlDefinitionType =
  | NumberControlDefinition
  | BooleanControlDefinition
  | ComboboxControlDefinition
  | HueControlDefinition
  | ColorControlDefinition
  | AssetControlDefinition
  | RectControlDefinition
  | TextFieldControlDefinition;

interface ControlValues { [key: string]: unknown }
interface BaseControls { [key: string]: unknown }
```

## Audio

Set `audio: true` and call `audio()` in every frame. The [audio page](@/effects/audio.md#fields) explains each field and helps you choose.

```typescript
function audio(): AudioData;
function getAudioData(): AudioData; // the same function under its older name

interface AudioData {
  // Level and bands, 0 to 1 unless noted
  levelLinear: number; // overall level, weighted toward bass
  levelDb: number; // the same in decibels, -100 to 0
  levelShort: number; // smoothed quickly
  levelLong: number; // smoothed slowly
  bass: number; // 20 to 80 Hz
  mid: number; // 80 Hz to 1.8 kHz
  treble: number; // 1.8 to 20 kHz
  bassEnv: number; // the bands with a fast rise and a slow fall
  midEnv: number;
  trebleEnv: number;

  // Beats and attacks
  beat: number; // 1 for one frame after a bass attack, otherwise 0
  beatPulse: number; // jumps up on a beat, falls to 0 within 200 ms
  beatPhase: number; // position between two beats, 0 to 1
  beatConfidence: number; // how steady the tempo is, 0 to 1
  tempo: number; // 60 to 180 beats per minute, 120 when unknown
  onset: number; // 1 for one frame after an attack in any band
  onsetPulse: number; // like beatPulse, for onsets
  spectralFlux: number; // how much the spectrum is changing, 0 to 1
  spectralFluxBands: Float32Array; // rising energy in bass, mid, and treble

  // Spectrum
  frequency: Float32Array; // 200 bins in logarithmic steps, 20 Hz to 20 kHz, 0 to 1
  frequencyWeighted: Float32Array; // the same with a slight tilt toward the top
  frequencyRaw: Int8Array; // the same as whole numbers from 0 to 127
  melBands: Float32Array; // 24 bands spaced the way we hear pitch, 0 to 1
  melBandsNormalized: Float32Array; // the same with more contrast

  // Pitch
  chromagram: Float32Array; // strength of the 12 notes, C first, 0 to 1
  dominantPitch: number; // the strongest note, 0 to 11
  dominantPitchConfidence: number; // how strong it is, 0 to 1
  harmonicHue: number; // dominantPitch times 30, in degrees

  // Simple descriptors
  swell: number; // largest of the pulses, flux, and level, falls slowly
  momentum: number; // mid minus bass, smoothed, -1 to 1
  density: number; // mostly levelLinear
  brightness: number; // rises with treble, 0.22 in silence
  rolloff: number; // rises with treble, 0.46 in silence
  roughness: number; // the gap between mid and treble
  chordMood: number; // mid minus about half the bass, -1 to 1
  width: number; // always 0.5
  spread: number; // always about 0.47
}

const FFT_SIZE: 200; // length of frequency, frequencyWeighted, and frequencyRaw
const MEL_BANDS: 24; // length of melBands and melBandsNormalized
const PITCH_CLASSES: 12; // length of chromagram
```

### Audio helpers

```typescript
function getMelRange(audio: AudioData, startBand: number, endBand: number): number; // average of melBandsNormalized, without endBand
function getFrequencyRange(frequency: Float32Array, start: number, end: number): number; // average of the bins, without end
function getBassLevel(frequency: Float32Array): number; // bins 0 to 9
function getMidLevel(frequency: Float32Array): number; // bins 10 to 79
function getTrebleLevel(frequency: Float32Array): number; // bins 80 to 199
function normalizeFrequencyBin(value: number, max?: number): number; // value / max, max is 128 unless you set it

function getPitchEnergy(audio: AudioData, pitchClass: number | string): number; // chromagram entry for 9 or "A"
function getPitchClassName(pitchClass: number): string; // 9 becomes "A"
function getPitchClassIndex(name: string): number; // "A" becomes 9. Sharps only: "C#", not "Db"
function pitchClassToHue(pitchClass: number): number; // notes around the circle of fifths, in degrees

function getHarmonicColor(audio: AudioData, saturation?: number, lightness?: number): [number, number, number];
function getMoodColor(
  majorColor: [number, number, number],
  minorColor: [number, number, number],
  audio: AudioData,
): [number, number, number];

function isOnBeat(audio: AudioData, division?: number, tolerance?: number): boolean; // near a beat, by beatPhase
function getBeatAnticipation(audio: AudioData, anticipation?: number): number; // rises to 1 just before a beat
function smoothValue(currentValue: number, previousValue: number, smoothing?: number): number;
```

- **For bass, mid, and treble, read the fields** `bass`, `mid`, and `treble`. `getBassLevel` and its two siblings average fixed groups of bins, and in this logarithmic spectrum the first ten bins only reach about 28 Hz.
- `getHarmonicColor` returns red, green, and blue from 0 to 1. `getMoodColor` returns whatever units you pass in. It mixes by `chordMood`, so bass-heavy sound leans toward the second color. It does not detect major or minor.
- `smoothValue` depends on the frame rate. Use [`smoothed`](#motion) or [`smoothApproach`](#math) in new effects.

## Screen colors

Set `screen: true` and call `getScreenZoneData()` in every frame. [TypeScript effects](@/effects/typescript-effects.md#screen) has an example.

```typescript
function getScreenZoneData(): ScreenZoneData;

interface ScreenZoneData {
  width: number; // columns in the grid
  height: number; // rows in the grid
  hue: Float32Array; // 0 to 360, row by row from the top left
  saturation: Float32Array; // 0 to 1
  lightness: Float32Array; // 0 to 1
}
```

## Input

Set `input: true` and call `getInputData()` in every frame. [Input and touch](@/effects/typescript-effects.md#input-and-touch) explains how to use it and what permission it needs. Outside of Hypercolor it returns an idle state, so your effect still runs.

```typescript
function getInputData(): InputData;

interface InputData extends InputAvailability {
  keyboard: KeyboardInputState;
  mouse: MouseInputState;
  touch: TouchInputState;
  deviceButtons: DeviceButtonInputState;
  dropped: number; // events lost in this frame because too many arrived
}

// not exported. Describes keyboard and mouse capture. Touches can arrive without it
interface InputAvailability {
  declared: boolean; // the effect asked for input
  routed: boolean; // input reaches this effect
  healthy: boolean; // the capture works
  fresh: boolean; // its data is recent
  degraded: boolean; // it works with limits
}
```

### Keyboard

```typescript
interface KeyboardInputState {
  keys: Record<string, boolean>; // held now
  recent: string[]; // pressed since the last frame
  events: KeyInputEvent[]; // in order
}

interface KeyInputEvent {
  kind: "key";
  source: string;
  key: string;
  state: KeyEventState;
  atMs: number;
  seq: number;
  physicalCode?: string;
  repeatCount: number;
}

type KeyEventState = "pressed" | "released" | "repeated";
```

`keys` holds several names for the same key, so `keys["a"]`, `keys["A"]`, and `keys["KeyA"]` all work.

### Mouse

```typescript
interface MouseInputState {
  nx: number; // position on your canvas, 0 to 1
  ny: number;
  x: number; // position in screen pixels
  y: number;
  mode: MouseMode;
  available: boolean; // false when the position is unknown
  down: boolean; // any button
  buttons: Record<string, boolean>;
  velocity: number;
  scroll: MouseScrollState;
  events: MouseInputEvent[];
}

type MouseMode = "none" | "absolute" | "virtual";
type MouseInputEvent = MouseButtonInputEvent | MouseScrollInputEvent;

interface MouseButtonInputEvent {
  kind: "button";
  button: string;
  state: KeyEventState;
  source: string;
  atMs: number;
  seq: number;
  physicalCode?: string;
  repeatCount: number;
}

interface MouseScrollInputEvent {
  kind: "scroll";
  deltaX: number;
  deltaY: number;
  unit: MouseScrollUnit;
  phase: MouseScrollPhase;
  momentumPhase: MouseScrollPhase;
  source: string;
  atMs: number;
  seq: number;
  physicalCode?: string;
  repeatCount: number;
}

// Scrolling in this frame. 120 line units are one notch of a mouse wheel
interface MouseScrollState { line120X: number; line120Y: number; pixelX: number; pixelY: number }
type MouseScrollUnit = "line120" | "pixels";
type MouseScrollPhase =
  | "none" | "may_begin" | "began" | "changed" | "stationary" | "ended" | "cancelled";
```

### Touches { #touch-surfaces }

```typescript
interface TouchInputState {
  touches: TouchContact[]; // every contact that is down, where it is now
  down: boolean; // any contact
  events: TouchInputEvent[]; // landings and lifts since the last frame
}

interface TouchContact {
  device: string; // Hypercolor's id of the device
  contact: number; // stays the same until this contact lifts
  x: number; // position on the device, 0 to 1, from its first LED
  y: number;
  pressure: number; // 0 to 1
  canvas: TouchCanvasPoint | null; // position in your drawing
}

interface TouchCanvasPoint {
  x: number; // where to draw
  y: number;
  nx: number; // the same point, 0 to 1
  ny: number;
}

interface TouchInputEvent extends TouchContact {
  kind: "touch";
  phase: TouchPhase;
  source: string;
  atMs: number;
  seq: number;
  physicalCode?: string; // set when the touch is a key press
  repeatCount: number;
}

type TouchPhase = "began" | "ended" | "cancelled";
```

- `canvas` is the spot under the finger in your own drawing. It already accounts for the device's place in the layout and for the part of the zone your layer covers. It is `null` when there is no single such spot: the device is not in the layout, it is there more than once, or the finger is outside your layer.
- A finger that moves sends no event. Read `touches` in every frame to follow it.
- `cancelled` means that the contact was lost, not lifted.
- Keyboards that know which light sits under which key report key presses here too, with `physicalCode` set.

### Device buttons

```typescript
interface DeviceButtonInputState {
  buttons: Record<string, boolean>; // held on any device, by name
  held: DeviceButtonHold[]; // the same, with the device
  events: DeviceButtonInputEvent[];
}

interface DeviceButtonHold { device: string; button: string }

interface DeviceButtonInputEvent extends DeviceButtonHold {
  kind: "device_button";
  state: KeyEventState;
  source: string;
  atMs: number;
  seq: number;
  physicalCode?: string;
  repeatCount: number;
}
```

All events share a few fields. `atMs` is when it happened, in milliseconds on a clock of its own. `seq` always goes up. `source` names where it came from, and `repeatCount` says how many equal events were folded into this one.

### Input helpers

```typescript
class PressEnvelope {
  constructor(options?: PressEnvelopeOptions);
  feed(events: readonly KeyInputEvent[], nowMs?: number): void; // once per frame
  value(key: string): number; // 0 to 1
  total(): number; // sum over all keys
}
function pressEnvelope(options?: PressEnvelopeOptions): PressEnvelope;
interface PressEnvelopeOptions { attackMs?: number; decayMs?: number } // 20 and 350

class TypingRate {
  constructor(options?: TypingRateOptions);
  feed(events: readonly KeyInputEvent[], nowMs?: number): void; // once per frame
  rate(): number; // key presses per second
}
function typingRate(options?: TypingRateOptions): TypingRate;
interface TypingRateOptions { windowMs?: number } // 2000

function wasdVector(keys: Record<string, boolean>): { x: number; y: number }; // WASD and arrows, -1 to 1, y points down
function keyToGridPosition(key: string): { x: number; y: number } | null; // rough place on a standard QWERTY board, 0 to 1
```

`PressEnvelope` and `TypingRate` only know the time from the events you feed them. For values that keep falling while nobody types, pass `nowMs`, which has to be on the same clock as `atMs`. Carry that clock forward yourself:

```typescript
import { canvas, getInputData, pressEnvelope } from "hypercolor";

export default canvas.stateful(
  "Key Glow",
  { tint: "#80ffea" },
  () => {
    const envelope = pressEnvelope({ decayMs: 600 });
    let last: number | undefined;
    let clock = 0;

    return (ctx, time, controls) => {
      const { events } = getInputData().keyboard;
      clock += (time - (last ?? time)) * 1000;
      last = time;
      for (const event of events) clock = Math.max(clock, event.atMs);
      envelope.feed(events, clock);

      ctx.fillStyle = "#000";
      ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
      ctx.globalAlpha = Math.min(1, envelope.total());
      ctx.fillStyle = controls.tint as string;
      ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
      ctx.globalAlpha = 1;
    };
  },
  { input: true },
);
```

## The `engine` object { #engine }

Hypercolor puts a global `engine` object into the page. The functions above read from it, and importing anything from `hypercolor` gives TypeScript its type. In a plain browser it does not exist, so guard direct reads with `globalThis.engine?.`.

| Member | What it is |
| --- | --- |
| `time`, `deltaTime`, `frame` | Seconds, seconds since the last frame, and frame number. They stop while output is paused |
| `width`, `height` | Canvas size in pixels |
| `audio` | The fields of `AudioData`, plus `rms`, `peak`, `bpm`, `confidence`, and `freq` for LightScript effects. `beat` and `onset` are `true` or `false` here |
| `zone` | Screen colors: `width`, `height`, `hue` (0 to 360), `saturation` and `lightness` (0 to 100 here) |
| `getSensorValue(name)` | A sensor's `{ value, min, max, unit }`. An unknown sensor gives 0 between 0 and 100 |
| `sensorList`, `sensors` | The names of all sensors, and all readings by name |
| `setSensorValue(name, value, min, max, unit)` | Sets a reading yourself, for tests |
| `keyboard`, `mouse`, `touch`, `deviceButtons` | The states described under [Input](#input), with the extra methods below |
| `inputAvailability`, `inputDropped` | The remaining fields of `InputData` |

```typescript
interface EngineKeyboard extends KeyboardInputState {
  isKeyDown(key: string): boolean;
  wasKeyPressed(key: string): boolean; // since the last frame
  consumePressedKeys(): string[]; // returns recent and empties it
}
interface EngineMouse extends MouseInputState { isDown(button?: string | number): boolean }
interface EngineTouch extends TouchInputState { isDown(device?: string): boolean }
interface EngineDeviceButtons extends DeviceButtonInputState { isDown(button?: string, device?: string): boolean }
```

## Palettes

The [palettes page](@/effects/palettes.md) lists the names.

```typescript
function paletteNames(): string[];
function getPalette(name: string): PaletteEntry | undefined;
function createPaletteFn(paletteName: string): PaletteFn;
function samplePalette(paletteName: string, t: number): [number, number, number]; // 0 to 1 per channel
function samplePaletteCSS(paletteName: string, t: number, alpha?: number): string;

type PaletteFn = (t: number, alpha?: number) => string; // t from 0 to 1, returns a CSS color

interface PaletteEntry {
  readonly id: string;
  readonly name: string;
  readonly mood: readonly string[];
  readonly stops: readonly string[]; // hex colors
  readonly iq: { a: number[]; b: number[]; c: number[]; d: number[] }; // cosine coefficients for shaders
  readonly accent: string;
  readonly background: string;
}
```

An unknown name gives magenta, so a typo is easy to see.

## Color

Hue is in degrees and wraps around. Saturation, value, and lightness run from 0 to 1. The channels of `Rgb` and `Rgba`, alpha included, run from 0 to 255.

```typescript
interface Rgb { r: number; g: number; b: number }
interface Rgba { r: number; g: number; b: number; a: number }
interface Hsv { h: number; s: number; v: number }
interface Hsl { h: number; s: number; l: number }
interface LinearRgba { r: number; g: number; b: number; a: number } // linear light, 0 to 1
interface Oklab { l: number; a: number; b: number; alpha: number }

function hexToRgb(source: string, fallback: Rgb): Rgb; // 3 or 6 digits
function hexToRgba(source: string, fallback: Rgba): Rgba; // 3, 4, 6, or 8 digits
function rgbToHex(rgb: Rgb): string; // "#rrggbb"

function hsvToRgb(h: number, s: number, v: number): Rgb;
function hslToRgb(h: number, s: number, l: number): Rgb;
function hslToRgbUnit(h: number, s: number, l: number): [number, number, number]; // 0 to 1 per channel
function rgbToHsv(rgb: Rgb): Hsv;
function rgbToHsl(rgb: Rgb): Hsl;

function scaleRgb(rgb: Rgb, factor: number): Rgb; // brighter or darker
function wrapHue(hue: number): number; // into 0 to 360
function unitToByte(value: number): number; // 0 to 1 into 0 to 255

function srgbToLinear(c: number): number; // one channel, 0 to 1
function linearToSrgb(c: number): number;
function rgbToLinear(rgb: Rgb): LinearRgba;
function linearToRgba(linear: LinearRgba): Rgba;
function linearToOklab(linear: LinearRgba): Oklab;
function oklabToLinear(lab: Oklab): LinearRgba;

function linearLuma(linear: LinearRgba): number; // perceived brightness
const LUMA_R: 0.2126; // the weights linearLuma uses
const LUMA_G: 0.7152;
const LUMA_B: 0.0722;
```

`hexToRgb` and `hexToRgba` return your `fallback` when the text is not a valid color. `hexToRgb` also rejects colors with alpha instead of dropping it.

[Color science](@/effects/color-science.md) explains when to use linear light and Oklab. Shaders have their own [color helpers](@/effects/glsl-effects.md#color-helpers).

## Math

```typescript
function clamp(value: number, min: number, max: number): number;
function saturate(value: number): number; // clamp to 0 and 1
function lerp(a: number, b: number, t: number): number;
function mix(a: number, b: number, t: number): number; // the same as lerp
function inverseLerp(a: number, b: number, value: number): number;
function step(edge: number, value: number): number;
function smoothstep(edge0: number, edge1: number, value: number): number;

// Move toward a target at the same speed on every frame rate.
// Higher lambda is faster, and dt is in seconds
function smoothApproach(current: number, target: number, lambda: number, dt: number): number;
function smoothAsymmetric(
  current: number,
  target: number,
  attackLambda: number, // while rising
  decayLambda: number, // while falling
  dt: number,
): number;
```

### Scaling { #scaling }

```typescript
function scaleContext(source: CanvasSize, designBasis?: DesignBasis): ScaleContext;

interface CanvasSize { readonly width: number; readonly height: number }
interface DesignBasis { width: number; height: number }

interface ScaleContext {
  readonly width: number; // real canvas size
  readonly height: number;
  readonly sx: number; // real width divided by design width
  readonly sy: number;
  readonly scale: number; // the smaller of the two
  dx(x: number): number; // design position to pixels
  dy(y: number): number;
  dw(w: number): number; // design size to pixels
  dh(h: number): number;
  ds(value: number): number; // radii, line widths, and font sizes
  nx(t: number): number; // 0 to 1 to pixels
  ny(t: number): number;
}
```

Call `scaleContext(ctx.canvas, { width: 320, height: 200 })` at the top of your draw function and draw through it. Your effect then fills a canvas of any size.

## Motion

Create these once, in `canvas.stateful()` or in a face's setup, and call them in every frame. All times are in seconds.

```typescript
// Follows a target and covers half the remaining distance every halflife seconds
class Smoothed {
  constructor(initial: number, halflife: number);
  value: number;
  update(target: number, dt: number): number;
  snap(value: number): void; // jump there
}
function smoothed(initial: number, halflife: number): Smoothed;

// Follows a target like a spring. Less damping gives more overshoot
class Spring {
  constructor(initial: number, options?: SpringOptions);
  value: number;
  velocity: number;
  update(target: number, dt: number): number;
  snap(value: number): void;
  settled(target: number, epsilon?: number): boolean;
}
function spring(initial: number, options?: SpringOptions): Spring;
interface SpringOptions { stiffness?: number; damping?: number } // 170 and 26

// Glides to each new target over a fixed time
class Transition {
  constructor(duration: number, easing?: EasingFn);
  update(target: number, now: number): number; // now is the current time, not dt
}
function transitionOnChange(duration: number, easing?: EasingFn): Transition;

// One movement from a to b. You pass the time since it started
class Tween {
  constructor(from: number, to: number, duration: number, easing?: EasingFn);
  at(elapsed: number): number;
  done(elapsed: number): boolean;
}
function tween(from: number, to: number, duration: number, easing?: EasingFn): Tween;

// Several named movements in sequence
class Timeline {
  constructor();
  add(name: string, start: number, duration: number, easing?: EasingFn): this;
  after(name: string, duration: number, gap?: number, easing?: EasingFn): this; // starts when the others end
  progress(name: string, elapsed: number): number; // 0 to 1
  done(elapsed: number): boolean;
  duration(): number;
}
function timeline(): Timeline;
```

`easing` is `easeOutCubic` unless you pass another. These are available, and your own function works too:

```typescript
type EasingFn = (t: number) => number;

function linear(t: number): number;
function easeInQuad(t: number): number;
function easeOutQuad(t: number): number;
function easeInOutQuad(t: number): number;
function easeInCubic(t: number): number;
function easeOutCubic(t: number): number;
function easeInOutCubic(t: number): number;
function easeOutBack(t: number): number; // overshoots once
function easeOutElastic(t: number): number; // overshoots and rings
```

## Layout

Rectangles and points for faces, though they work in any effect. Everything is in pixels.

```typescript
interface Rect { x: number; y: number; width: number; height: number }
interface Point { x: number; y: number }

function grid(area: Rect, cols: number, rows: number, gap?: number): Rect[]; // row by row
function rail(area: Rect, n: number, gap?: number): Rect[]; // n columns side by side
function ring(area: Rect, n: number, options?: RingOptions): Point[]; // n points on a circle, clockwise from the top
function polar(centerPoint: Point, radius: number, angle: number): Point; // radians, 0 points right, clockwise
function center(area: Rect): Point;
function inset(area: Rect, amount: number): Rect;
function anchor(area: Rect, position: AnchorPosition, size: AnchorSize, margin?: number): Rect;

// Finds the largest font size that fits, sets ctx.font to it, and returns it
function fitText(ctx: CanvasRenderingContext2D, text: string, rect: Rect, options?: FitTextOptions): number;

interface RingOptions { radiusFrac?: number; startAngle?: number }
interface AnchorSize { width: number; height: number }
type AnchorPosition =
  | "top-left" | "top" | "top-right"
  | "left" | "center" | "right"
  | "bottom-left" | "bottom" | "bottom-right";
interface FitTextOptions {
  family?: string; // sans-serif
  weight?: number | string; // 600
  minSize?: number; // 6
  maxSize?: number; // the height of the rectangle
}
```

## Gauges

The plain functions draw a gauge once. `createArcGauge`, `createBarGauge`, and `createRingGauge` return a gauge that sweeps in at first and then glides to each new value. Gauge values run from 0 to 1.

```typescript
function arcGauge(ctx: CanvasRenderingContext2D, opts: ArcGaugeOptions): void;
function barGauge(ctx: CanvasRenderingContext2D, opts: BarGaugeOptions): void;
function ringGauge(ctx: CanvasRenderingContext2D, opts: RingGaugeOptions): void;
function sparkline(ctx: CanvasRenderingContext2D, opts: SparklineOptions): void;

function createArcGauge(base: Omit<ArcGaugeOptions, "value">, animate?: GaugeAnimateOptions): AnimatedArcGauge;
function createBarGauge(base: Omit<BarGaugeOptions, "value">, animate?: GaugeAnimateOptions): AnimatedBarGauge;
function createRingGauge(base: Omit<RingGaugeOptions, "value">, animate?: GaugeAnimateOptions): AnimatedRingGauge;

interface GaugeAnimateOptions { duration?: number; easing?: EasingFn } // 0.6 seconds

interface ArcGaugeOptions {
  cx: number;
  cy: number;
  radius: number;
  thickness: number;
  value: number;
  fillColor: string | readonly [string, string]; // two colors make a gradient
  trackColor?: string;
  startAngle?: number; // radians, bottom left unless you set it
  sweep?: number; // radians, 270 degrees unless you set it
  glow?: number; // 0 to 1
  cap?: CanvasLineCap;
}

interface BarGaugeOptions {
  x: number;
  y: number;
  width: number;
  height: number;
  value: number;
  fillColor: string | readonly [string, string];
  trackColor?: string;
  borderRadius?: number;
  direction?: "horizontal" | "vertical";
  glow?: number;
  label?: string;
  labelFont?: string;
  labelColor?: string;
}

interface RingGaugeOptions {
  cx: number;
  cy: number;
  radius: number;
  thickness?: number;
  value: number;
  color: string;
  trackColor?: string;
  valueText?: string; // drawn in the middle
  valueFont?: string;
  valueColor?: string;
  label?: string; // drawn below valueText
  labelFont?: string;
  labelColor?: string;
  glow?: number;
}

interface SparklineOptions {
  x: number;
  y: number;
  width: number;
  height: number;
  values: number[]; // newest last
  range: [number, number];
  color: string;
  lineWidth?: number;
  fill?: boolean; // true unless you set it
  fillOpacity?: number;
  bands?: SparklineBand[];
  drawIn?: number; // how much of the line to show, 0 to 1
}
interface SparklineBand { min: number; color: string } // line color from this value up

interface AnimatedArcGauge {
  draw(ctx: CanvasRenderingContext2D, value: number, time: number): void;
  value(): number;
}
interface AnimatedBarGauge {
  draw(ctx: CanvasRenderingContext2D, value: number, time: number, overrides?: Partial<Omit<BarGaugeOptions, "value">>): void;
  value(): number;
}
interface AnimatedRingGauge {
  draw(ctx: CanvasRenderingContext2D, value: number, time: number, overrides?: Partial<Omit<RingGaugeOptions, "value">>): void;
  value(): number;
}

// Keeps the newest values for a sparkline
class ValueHistory {
  constructor(capacity: number);
  push(value: number): void;
  values(): number[]; // newest last
  latest(): number;
  readonly length: number;
}
```

## Faces

What a face's setup and update functions receive. [Display faces](@/effects/display-faces.md) explains how to use it.

```typescript
interface FaceContext {
  container: HTMLDivElement;
  canvas: HTMLCanvasElement; // above the container's elements
  ctx: CanvasRenderingContext2D; // the 2D context of that canvas
  width: number;
  height: number;
  circular: boolean;
  scale: number; // screen size compared with designBasis
  dpr: number;
  display: FaceDisplayInfo;
}

type FaceUpdateFn = (
  time: number,
  controls: Record<string, unknown>,
  sensors: SensorAccessor,
  audio: AudioAccessor,
  data: FaceDataSources,
) => void;

interface FaceDisplayInfo {
  shape: FaceDisplayShape;
  class: FaceDisplayClass;
  circular: boolean;
  aspect: number; // width divided by height
  safeArea: Rect; // the largest rectangle a round screen does not cut off
}
type FaceDisplayShape = "round" | "square" | "tall" | "wide";
type FaceDisplayClass = "panel" | "pump-lcd" | "strip";

interface SensorAccessor {
  read(label: string): SensorReading | null;
  list(): string[];
  normalized(label: string): number; // 0 to 1, or 0 for an unknown sensor
  formatted(label: string): string; // such as "65°C", or "--"
}
interface SensorReading { value: number; min: number; max: number; unit: string }

interface AudioAccessor {
  data(): AudioData;
  available(): boolean;
}

interface FaceDataSources {
  media: MediaAccessor; // needs media: true
  net: NetAccessor; // needs net: true
  lighting: LightingAccessor; // needs lighting: true
}

interface MediaAccessor {
  state(): MediaInfo;
  available(): boolean;
  positionMs(): number; // runs on smoothly between updates
  progress(): number; // 0 to 1
}
interface MediaInfo {
  available: boolean;
  playing: boolean;
  track: string;
  artist: string;
  album: string;
  artDataUrl: string | null;
  positionMs: number;
  durationMs: number;
  player: string;
}

interface NetAccessor { state(): NetInfo }
interface NetInfo { rxBps: number; txBps: number; iface: string } // bytes per second

interface LightingAccessor { state(): LightingInfo }
interface LightingInfo { sceneName: string | null; effectNames: string[]; dominantColors: string[] }

// What Hypercolor tells the page about the screen. ctx.display is the friendlier form
interface InjectedDisplayDescriptor {
  apiVersion: number;
  width: number;
  height: number;
  circular: boolean;
  shape: string;
  class: string;
  safeArea: { x: number; y: number; width: number; height: number };
  targetFps: number;
  pixelFormat: string;
}
```

### Face colors and sizes

```typescript
const palette: {
  readonly electricPurple: string;
  readonly neonCyan: string;
  readonly coral: string;
  readonly electricYellow: string;
  readonly successGreen: string;
  readonly errorRed: string;
  readonly fg: { readonly primary: string; readonly secondary: string; readonly tertiary: string };
  readonly bg: { readonly deep: string; readonly surface: string; readonly raised: string; readonly overlay: string };
};
const spacing: { readonly xs: 4; readonly sm: 8; readonly md: 16; readonly lg: 24; readonly xl: 32; readonly xxl: 48 };
const radius: { readonly sm: 4; readonly md: 8; readonly lg: 16; readonly full: 9999 };
const sensorColors: {
  readonly load: { readonly low: string; readonly mid: string; readonly high: string; readonly gradient: readonly string[] };
  readonly temperature: { readonly cool: string; readonly warm: string; readonly hot: string; readonly gradient: readonly string[] };
  readonly memory: { readonly free: string; readonly used: string; readonly gradient: readonly string[] };
};

function colorByValue(value: number, stops: readonly string[]): string; // 0 to 1 along the stops
function lerpColor(a: string, b: string, t: number): string;
function withAlpha(color: string, alpha: number): string;
function parseHex(hex: string): [number, number, number, number]; // 0 to 255 per channel
function withGlow(ctx: CanvasRenderingContext2D, color: string, intensity: number, fn: () => void): void; // everything fn draws glows
```

The color functions take hex colors only. The exported `palette` holds these fixed face colors and has nothing to do with [`paletteControl`](#factories).

## Classes

`canvas()` and `effect()` create one of these classes for you. Extend one yourself only if you need control over the life of the effect that the functions do not give you.

```typescript
abstract class BaseEffect<T> {
  constructor(config: EffectConfig);
  initialize(): Promise<void>;
  update(force?: boolean): void; // reads the controls again
  stop(): void;
}
abstract class CanvasEffect<T> extends BaseEffect<T> {
  constructor(config: CanvasEffectConfig);
}
abstract class WebGLEffect<T> extends BaseEffect<T> {
  constructor(config: WebGLEffectConfig);
}

interface EffectConfig { id: string; name: string; debug?: boolean; designBasis?: DesignBasis }
interface CanvasEffectConfig extends EffectConfig { backgroundColor?: string }
interface WebGLEffectConfig extends EffectConfig {
  fragmentShader: string;
  vertexShader?: string;
  audioReactive?: boolean;
  inputReactive?: boolean;
  preserveDrawingBuffer?: boolean;
}

function initializeEffect(initFunction: () => void, options?: InitOptions): void; // runs it when the page is ready
interface InitOptions { mode?: InitializationMode; onReady?: () => void; instance?: object }
type InitializationMode = "immediate" | "deferred" | "metadata-only";
```

A `CanvasEffect` implements `initializeControls`, `getControlValues`, `applyControls`, and `draw`, and its canvas is cleared before each `draw`. A `WebGLEffect` implements `initializeControls`, `getControlValues`, `createUniforms`, and `updateUniforms`.

## Debugging

```typescript
function createDebugLogger(namespace: string, enabled?: boolean): (...args: unknown[]) => void;
function debug(...args: unknown[]): void;
function printStartupBanner(): void;

interface RGBColor { r: number; g: number; b: number }
interface HSLColor { h: number; s: number; l: number }
type UpdateFunction = (force?: boolean) => void;
```

The loggers write to the console, which you read with [`hypercolor effects console`](@/effects/dev-workflow.md#read-what-your-effect-printed). Start the arguments with `"warn"` or `"error"` to set the level.
