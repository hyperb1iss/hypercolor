import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'

import { HYPERCOLOR_FORMAT_VERSION } from './constants'
import { faceFontFaceCss } from './fonts'
import { injectColorPrelude } from './glsl-prelude'
import { artifactIdFromEntry, extractArtifactMetadata } from './metadata'
import type { BuildArtifactResult, BuildArtifactsOptions, BuildControlDef, PresetDef } from './types'

function discoverEntryPathsInRoot(root: string): string[] {
    if (!existsSync(root)) return []

    const entries: string[] = []
    for (const dirent of readdirSync(root, { withFileTypes: true })) {
        if (!dirent.isDirectory()) continue
        const mainFile = join(root, dirent.name, 'main.ts')
        if (existsSync(mainFile)) entries.push(mainFile)
    }

    return entries.sort()
}

export function discoverWorkspaceEntries(workspaceRoot: string, roots: string[]): string[] {
    return roots.flatMap((root) => discoverEntryPathsInRoot(resolve(workspaceRoot, root)))
}

function escapeAttr(value: string): string {
    return value.replaceAll('&', '&amp;').replaceAll('"', '&quot;')
}

/** Cover artwork filename discovered alongside an artifact's `main.ts`. */
const COVER_FILE_NAME = 'cover.webp'

/**
 * Covers ride inline in every built artifact, so an oversized source image
 * inflates the HTML for each daemon metadata scan. Warn rather than fail so a
 * local build still completes with placeholder art.
 */
const COVER_WARN_BYTES = 256 * 1024

/**
 * Read `cover.webp` sitting beside the entrypoint and return it as a data URI.
 *
 * Colocating the image with the source keeps artwork versioned next to the
 * effect it belongs to, and embedding at build time means a rebuild can never
 * drop it the way hand-editing the emitted HTML would.
 */
function coverDataUri(entryPath: string): string | undefined {
    const coverPath = join(dirname(entryPath), COVER_FILE_NAME)
    if (!existsSync(coverPath)) return undefined

    const bytes = readFileSync(coverPath)
    if (bytes.byteLength > COVER_WARN_BYTES) {
        console.warn(
            `⚠️  ${coverPath} is ${(bytes.byteLength / 1024).toFixed(0)}KB; ` +
                `covers embed inline, so keep them under ${COVER_WARN_BYTES / 1024}KB`,
        )
    }

    return `data:image/webp;base64,${bytes.toString('base64')}`
}

function stringifyDefaultValue(value: unknown): string {
    if (value && typeof value === 'object' && 'x' in value && 'y' in value && 'width' in value && 'height' in value) {
        const rect = value as { x: number; y: number; width: number; height: number }
        return [rect.x, rect.y, rect.width, rect.height].join(',')
    }

    return String(value)
}

function controlToMeta(control: BuildControlDef): string {
    const attrs: string[] = [`property="${escapeAttr(control.id)}"`]

    if (control.label) attrs.push(`label="${escapeAttr(control.label)}"`)
    attrs.push(`type="${escapeAttr(control.type)}"`)
    if (control.min != null) attrs.push(`min="${control.min}"`)
    if (control.max != null) attrs.push(`max="${control.max}"`)
    if (control.step != null) attrs.push(`step="${control.step}"`)
    if (control.default != null) attrs.push(`default="${escapeAttr(stringifyDefaultValue(control.default))}"`)
    if (control.values?.length) attrs.push(`values="${control.values.map(escapeAttr).join(',')}"`)
    if (control.tooltip) attrs.push(`tooltip="${escapeAttr(control.tooltip)}"`)
    if (control.group) attrs.push(`group="${escapeAttr(control.group)}"`)
    if (control.aspectLock != null) attrs.push(`aspectLock="${control.aspectLock}"`)
    if (control.preview) attrs.push(`preview="${control.preview}"`)
    if (control.mediaKind) attrs.push(`media-kind="${escapeAttr(control.mediaKind)}"`)

    return `  <meta ${attrs.join(' ')} />`
}

function presetToMeta(preset: PresetDef): string {
    const attrs = [`preset="${escapeAttr(preset.name)}"`]
    if (preset.id) attrs.push(`preset-id="${escapeAttr(preset.id)}"`)
    if (preset.description) attrs.push(`preset-description="${escapeAttr(preset.description)}"`)
    attrs.push(`preset-controls='${JSON.stringify(preset.controls)}'`)
    return `  <meta ${attrs.join(' ')} />`
}

function networkTag(sites: string[]): string {
    return sites.length > 0 ? `\n    <meta network-access="${escapeAttr(sites.join(', '))}" />` : ''
}

function effectHtml(args: {
    author: string
    builtinId?: string
    category?: string
    controlMetas: string[]
    cover?: string
    description: string
    jsBundle: string
    name: string
    presets: string[]
    renderer?: string
    audioReactive: boolean
    inputReactive: boolean
    screenReactive: boolean
    network: string[]
}): string {
    const presetBlock = args.presets.length > 0 ? `\n${args.presets.join('\n')}` : ''
    const categoryTag = args.category ? `\n    <meta category="${escapeAttr(args.category)}" />` : ''
    const builtinTag = args.builtinId ? `\n    <meta builtin-id="${escapeAttr(args.builtinId)}" />` : ''
    const rendererTag = args.renderer ? `\n    <meta renderer="${escapeAttr(args.renderer)}" />` : ''
    const coverTag = args.cover ? `\n    <meta cover="${escapeAttr(args.cover)}" />` : ''

    return `<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <meta name="hypercolor-version" content="${HYPERCOLOR_FORMAT_VERSION}" />
    <title>${escapeAttr(args.name)}</title>
    <meta description="${escapeAttr(args.description)}" />
    <meta publisher="${escapeAttr(args.author)}" />
    <meta audio-reactive="${args.audioReactive}" />
    <meta input-reactive="${args.inputReactive}" />
    <meta screen-reactive="${args.screenReactive}" />${networkTag(args.network)}${categoryTag}${builtinTag}${rendererTag}${coverTag}
${args.controlMetas.join('\n')}${presetBlock}
  </head>
  <body style="margin:0;overflow:hidden;background:#000;">
    <div id="exStage" style="position:relative;overflow:hidden;background:#000;width:100vw;height:100vh;">
      <canvas id="exCanvas" style="display:block;width:100%;height:100%;"></canvas>
    </div>
    <script>
${args.jsBundle}
    </script>
  </body>
</html>
`
}

function faceHtml(args: {
    author: string
    controlMetas: string[]
    cover?: string
    description: string
    fontFaceCss: string
    jsBundle: string
    name: string
    presets: string[]
    audioReactive: boolean
    dataSources: string[]
    network: string[]
}): string {
    const presetBlock = args.presets.length > 0 ? `\n${args.presets.join('\n')}` : ''
    const dataSourcesTag =
        args.dataSources.length > 0 ? `\n    <meta data-sources="${escapeAttr(args.dataSources.join(','))}" />` : ''
    const fontBlock = args.fontFaceCss ? `\n    <style>\n${args.fontFaceCss}\n    </style>` : ''
    const coverTag = args.cover ? `\n    <meta cover="${escapeAttr(args.cover)}" />` : ''

    return `<!DOCTYPE html>
<html lang="en" style="width:100%;height:100%;background:transparent;">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <meta name="hypercolor-version" content="${HYPERCOLOR_FORMAT_VERSION}" />
    <title>${escapeAttr(args.name)}</title>
    <meta description="${escapeAttr(args.description)}" />
    <meta publisher="${escapeAttr(args.author)}" />
    <meta audio-reactive="${args.audioReactive}" />${dataSourcesTag}${networkTag(args.network)}
    <meta category="display" />${coverTag}
${args.controlMetas.join('\n')}${presetBlock}${fontBlock}
  </head>
  <body style="margin:0;width:100%;height:100%;overflow:hidden;background:transparent;-webkit-user-select:none;user-select:none;">
    <div id="faceContainer" style="position:relative;overflow:hidden;width:100vw;height:100vh;background:transparent;">
      <canvas id="faceCanvas" style="position:absolute;top:0;left:0;width:100%;height:100%;pointer-events:none;z-index:2;"></canvas>
    </div>
    <script>
${args.jsBundle}
    </script>
  </body>
</html>
`
}

async function bundleEntry(entryPath: string, sdkAliasPath: string | undefined, minify: boolean): Promise<string> {
    const buildConfig = {
        entrypoints: [entryPath],
        format: 'iife',
        loader: {
            '.glsl': 'text',
        },
        minify,
        plugins: [
            {
                name: 'hypercolor-glsl-prelude',
                setup(build: Bun.PluginBuilder) {
                    build.onLoad({ filter: /\.glsl$/ }, async (args: { path: string }) => ({
                        contents: injectColorPrelude(await Bun.file(args.path).text()),
                        loader: 'text' as const,
                    }))
                },
            },
        ],
        sourcemap: 'none',
        target: 'browser',
        write: false,
    } as Bun.BuildConfig & {
        alias?: Record<string, string>
    }
    if (sdkAliasPath) {
        buildConfig.alias = { hypercolor: sdkAliasPath }
    }

    const result = await Bun.build(buildConfig)

    if (!result.success) {
        throw new Error(result.logs.map((log) => log.message).join('\n') || `Failed to bundle ${entryPath}`)
    }

    const output = result.outputs.at(0)
    if (!output) {
        throw new Error(`Bun.build produced no output for ${entryPath}`)
    }

    return output.text()
}

export async function buildArtifactDocument(options: {
    entryPath: string
    outDir: string
    minify?: boolean
    sdkAliasPath?: string
    fontAssetsDir?: string
}): Promise<BuildArtifactResult> {
    const id = artifactIdFromEntry(options.entryPath)
    const metadata = await extractArtifactMetadata(options.entryPath)
    const jsBundle = await bundleEntry(options.entryPath, options.sdkAliasPath, options.minify ?? false)
    const controlMetas = metadata.controls.map(controlToMeta)
    const presetMetas = metadata.presets.map(presetToMeta)
    const cover = coverDataUri(options.entryPath)
    const html =
        metadata.kind === 'face'
            ? faceHtml({
                  audioReactive: metadata.audioReactive,
                  author: metadata.author,
                  controlMetas,
                  cover,
                  dataSources: metadata.dataSources,
                  description: metadata.description,
                  fontFaceCss: faceFontFaceCss(metadata.controls, options.fontAssetsDir),
                  jsBundle,
                  name: metadata.name,
                  network: metadata.network,
                  presets: presetMetas,
              })
            : effectHtml({
                  audioReactive: metadata.audioReactive,
                  author: metadata.author,
                  builtinId: metadata.builtinId,
                  category: metadata.category,
                  controlMetas,
                  cover,
                  description: metadata.description,
                  inputReactive: metadata.inputReactive,
                  jsBundle,
                  name: metadata.name,
                  network: metadata.network,
                  presets: presetMetas,
                  renderer: metadata.renderer,
                  screenReactive: metadata.screenReactive,
              })

    return {
        bytes: new TextEncoder().encode(html).length,
        entryPath: options.entryPath,
        html,
        id,
        kind: metadata.kind,
        metadata,
        outputPath: join(options.outDir, `${id}.html`),
    }
}

export async function buildArtifacts(options: BuildArtifactsOptions): Promise<BuildArtifactResult[]> {
    mkdirSync(options.outDir, { recursive: true })

    const results: BuildArtifactResult[] = []
    for (const entryPath of options.entryPaths) {
        const artifact = await buildArtifactDocument({
            entryPath,
            fontAssetsDir: options.fontAssetsDir,
            minify: options.minify,
            outDir: options.outDir,
            sdkAliasPath: options.sdkAliasPath,
        })
        await writeArtifactIfChanged(artifact.outputPath, artifact.html)
        results.push(artifact)
    }

    if (options.prune) {
        const currentArtifacts = new Set(results.map((result) => resolve(result.outputPath)))
        for (const dirent of readdirSync(options.outDir, { withFileTypes: true })) {
            if (!dirent.isFile() || !dirent.name.endsWith('.html')) continue
            const outputPath = resolve(options.outDir, dirent.name)
            if (!currentArtifacts.has(outputPath)) rmSync(outputPath)
        }
    }

    return results
}

async function writeArtifactIfChanged(outputPath: string, html: string): Promise<void> {
    if (existsSync(outputPath) && readFileSync(outputPath, 'utf8') === html) {
        return
    }

    await Bun.write(outputPath, html)
}
