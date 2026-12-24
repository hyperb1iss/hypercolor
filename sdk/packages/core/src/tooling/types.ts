export type ArtifactKind = 'effect' | 'face'

export interface PresetDef {
    id?: string
    name: string
    description?: string
    controls: Record<string, unknown>
}

export interface ResolvedControlSpec {
    __type: string
    label: string
    defaultValue: unknown
    tooltip?: string
    group?: string
    meta: Record<string, unknown>
}

export interface ResolvedControlDef {
    key: string
    spec: ResolvedControlSpec
    uniformName?: string
}

export interface RegisteredArtifactDef {
    type?: 'canvas' | 'webgl' | 'face'
    name: string
    shader?: string
    description?: string
    author?: string
    audio?: boolean
    media?: boolean
    net?: boolean
    network?: string[]
    lighting?: boolean
    screen?: boolean
    input?: boolean
    category?: string
    builtinId?: string
    presets?: PresetDef[]
    controls: Record<string, unknown>
    resolvedControls: ResolvedControlDef[]
}

export interface BuildControlDef {
    id: string
    type: string
    label?: string
    tooltip?: string
    group?: string
    default?: unknown
    min?: number
    max?: number
    values?: string[]
    step?: number
    aspectLock?: number
    preview?: 'screen' | 'web' | 'canvas'
    mediaKind?: string
    /** Weights a font-picker control renders at; drives face font embedding. */
    fontWeights?: number[]
}

export interface ExtractedArtifactMetadata {
    kind: ArtifactKind
    name: string
    description: string
    author: string
    audioReactive: boolean
    screenReactive: boolean
    inputReactive: boolean
    /** Typed data sources the artifact opted into (`media`, `net`, `lighting`). */
    dataSources: string[]
    /** Sites the artifact asks to reach, for the owner to allow. */
    network: string[]
    category?: string
    builtinId?: string
    renderer?: string
    controls: BuildControlDef[]
    presets: PresetDef[]
}

export interface BuildArtifactResult {
    bytes: number
    entryPath: string
    html: string
    id: string
    kind: ArtifactKind
    metadata: ExtractedArtifactMetadata
    outputPath: string
}

export interface BuildArtifactsOptions {
    entryPaths: string[]
    outDir: string
    minify?: boolean
    prune?: boolean
    sdkAliasPath?: string
    /** Vendored font directory; auto-located (sdk/assets/fonts) if omitted. */
    fontAssetsDir?: string
}

export interface HtmlControlMetadata {
    property: string
    label: string
    type: string
    defaultValue?: string
    min?: number
    max?: number
    step?: number
    values: string[]
    tooltip?: string
    group?: string
    mediaKind?: string
}

export interface HtmlPresetMetadata {
    id?: string
    name: string
    description?: string
    controls: Record<string, string>
    parseError?: string
}

export interface ParsedHtmlArtifact {
    audioReactive?: string
    canvasHeight?: number
    canvasWidth?: number
    controls: HtmlControlMetadata[]
    cover?: string
    hasExternalAssets: boolean
    hasRenderSurface: boolean
    hasScript: boolean
    isFace: boolean
    presets: HtmlPresetMetadata[]
    publisher?: string
    title?: string
    version?: string
    description?: string
}

export interface ValidationMessage {
    check: string
    code: string
    message: string
}

export interface ValidationResult {
    errors: ValidationMessage[]
    file: string
    metadata: {
        audioReactive: boolean
        controls: number
        presets: number
        title: string
    }
    valid: boolean
    warnings: ValidationMessage[]
}

export interface InstallArtifactSuccess {
    file: string
    installedPath: string
    installedName?: string
    controls?: number
    presets?: number
    source?: 'daemon' | 'local'
    warnings: ValidationMessage[]
}

export interface InstallArtifactFailure {
    errors: string[]
    file: string
}

export interface InstallArtifactsOptions {
    cwd?: string
    daemonUrl?: string
    filePatterns?: string[]
    userEffectsDir?: string
}

export interface InstallArtifactsResult {
    failures: InstallArtifactFailure[]
    successes: InstallArtifactSuccess[]
}
