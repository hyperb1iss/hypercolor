import { describe, expect, test } from "bun:test"

import { analyze, defaults, runSoak, type JsonObject, type MetricSample } from "./graphics-pipeline-soak"

function metrics(inputP95Ms: number, inputSampleCount: number, sessionFullFrameCount: number): JsonObject {
    return {
        fps: { delivered: 60, target: 60, ceiling: 60 },
        frame_time: { p95_ms: 10 },
        memory: { daemon_rss_mb: 125.5 },
        input_latency: { p95_ms: inputP95Ms, sample_count: inputSampleCount },
        copies: {
            full_frame_count: 0,
            session_full_frame_count: sessionFullFrameCount,
            producer_full_frame_count: 0,
            producer_full_frame_kb: 0,
            publication_full_frame_count: 0,
            publication_full_frame_kb: 0,
        },
        display_output: {
            write_failures_total: 0,
            retry_attempts_total: 0,
            display_lane: { display_led_priority_wait_max_ms: 0 },
        },
        pacing: {
            output_error_frames: 0,
            full_frame_copy_frames: 0,
            gpu_readback_failed_frames: 0,
            preview_surface: 0,
            scene_canvas_forced_surface: 0,
        },
        render_surfaces: { scene_pool_saturation_reallocs: 0, direct_pool_saturation_reallocs: 0 },
        effect_health: {
            fallbacks_applied_total: 0,
            producer_gpu_readback_failures_total: 0,
            producer_gpu_cpu_materialization_blocked_total: 0,
            servo_session_create_failures_total: 0,
            servo_page_load_failures_total: 0,
            servo_detached_destroy_failures_total: 0,
            servo_soft_stalls_total: 0,
            servo_breaker_opens_total: 0,
            servo_render_queue_wait_max_ms: 0,
            servo_render_scene_queue_wait_max_ms: 0,
            servo_render_display_queue_wait_max_ms: 0,
            servo_render_pending_age_max_ms: 0,
            servo_render_queue_depth_max: 0,
            servo_render_superseded_total: 0,
            servo_renderer_load_wait_max_ms: 0,
            servo_renderer_load_failures_total: 0,
            servo_destroy_wait_max_ms: 0,
            sparkleflinger_display_finalize_misses_total: 0,
            sparkleflinger_display_finalize_surface_reallocs_total: 0,
            sparkleflinger_display_finalize_blocking_wait_max_ms: 0,
            sparkleflinger_display_finalize_rgba_attempts_total: 0,
            sparkleflinger_display_finalize_yuv_attempts_total: 0,
            sparkleflinger_display_finalize_successes_total: 0,
            sparkleflinger_display_finalize_latches_total: 0,
        },
        timeline: { frame_token: inputSampleCount },
    }
}

function samples(first: JsonObject, last: JsonObject): MetricSample[] {
    return [
        { receivedAtMs: 4_000, data: { ...first, timeline: { frame_token: 100 } } },
        { receivedAtMs: 5_500, data: { ...last, timeline: { frame_token: 101 } } },
        { receivedAtMs: 6_000, data: { ...last, timeline: { frame_token: 102 } } },
    ]
}

const specConfig = {
    ...defaults,
    durationMs: 7_000,
    requireMacosNativeCapture: true,
}

function activeStatus(
    inputSampleCount: number,
    sessionFullFrameCount: number,
    inputP95Ms: number,
    framesPublished: number,
    uptimeSeconds: number,
): JsonObject {
    const source = (kind: string, freshness: string, platform?: JsonObject): JsonObject => ({
        source_id: `source-${kind}`,
        kind,
        demanded: true,
        active_consumer_count: 1,
        state: "live",
        freshness,
        source_graph_generation: 9,
        session_generation: 3,
        ...(platform ? { platform } : {}),
    })
    return {
        identity: { instance_id: "daemon-1" },
        configuredTargetFps: 60,
        uptime_seconds: uptimeSeconds,
        capture_available: true,
        session_performance: {
            input_stage: {
                sample_count: inputSampleCount,
                p95_ms: inputP95Ms,
                cumulative_histogram: cumulativeHistogram(
                    inputSampleCount,
                    inputP95Ms,
                    framesPublished,
                ),
            },
            full_frame_cpu_copies: { count: sessionFullFrameCount },
        },
        input: {
            sources: [
                source("screen", "fresh", {
                    type: "macos_screen",
                    telemetry: {
                        publication_path: "native",
                        capture_session_generation: 7,
                        frames_published: framesPublished,
                    },
                }),
                source("audio", "fresh"),
                source("interaction", "not_applicable"),
            ],
        },
    }
}

function cumulativeHistogram(
    sampleCount: number,
    latestP95Ms: number,
    snapshotFrameToken: number,
): JsonObject {
    const historicalCount = Math.min(sampleCount, 10)
    const latestCount = sampleCount - historicalCount
    const counts = new Map<number, number>()
    counts.set(8, historicalCount)
    if (latestCount > 0) {
        const bucketIndex = Math.ceil(latestP95Ms * 10)
        counts.set(bucketIndex, (counts.get(bucketIndex) ?? 0) + latestCount)
    }
    return {
        bucket_width_us: 100,
        overflow_bucket_index: 4096,
        snapshot_frame_token: snapshotFrameToken,
        buckets: [...counts]
            .filter(([, count]) => count > 0)
            .map(([bucket_index, count]) => ({ bucket_index, count })),
    }
}

function setCumulativeHistogram(
    status: JsonObject,
    buckets: Array<[number, number]>,
    snapshotFrameToken: number,
): void {
    const inputStage = valueAt(status, ["session_performance", "input_stage"]) as JsonObject
    inputStage.cumulative_histogram = {
        bucket_width_us: 100,
        overflow_bucket_index: 4096,
        snapshot_frame_token: snapshotFrameToken,
        buckets: buckets.map(([bucket_index, count]) => ({ bucket_index, count })),
    }
}

function analyzeActive(first: JsonObject, last: JsonObject, intermediate: MetricSample[] = []) {
    const observed = samples(first, last)
    return analyze(
        specConfig,
        [observed[0]!, ...intermediate, ...observed.slice(1)],
        [],
        activeStatus(
            metricNumber(first, ["input_latency", "sample_count"]),
            metricNumber(first, ["copies", "session_full_frame_count"]),
            metricNumber(first, ["input_latency", "p95_ms"]),
            100,
            100,
        ),
        activeStatus(
            metricNumber(last, ["input_latency", "sample_count"]),
            metricNumber(last, ["copies", "session_full_frame_count"]),
            metricNumber(last, ["input_latency", "p95_ms"]),
            101,
            107,
        ),
    )
}

describe("Spec 76 graphics acceptance", () => {
    test("accepts bounded input latency with zero full-frame copy growth", () => {
        const report = analyzeActive(metrics(0.8, 10, 4), metrics(0.9, 11, 4))

        expect(report.ok).toBe(true)
        expect(report.summary.maxInputP95Ms).toBe(0.9)
        expect(report.summary.inputSampleCountDelta).toBe(1)
        expect(report.summary.sessionFullFrameCopyCountDelta).toBe(0)
    })

    test("rejects input latency above the one millisecond contract", () => {
        const report = analyzeActive(metrics(0.8, 10, 4), metrics(1.01, 11, 4))

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "input-stage p95 ms",
            ok: false,
            actual: 1.1,
            limit: 1,
        })
    })

    test("rejects session full-frame copy growth", () => {
        const report = analyzeActive(metrics(0.8, 10, 4), metrics(0.9, 11, 5))

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "session full-frame-copy count delta",
            ok: false,
            actual: 1,
            limit: 0,
        })
    })

    test("does not count a warmup copy as steady-state growth", () => {
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 10, 5), metrics(0.9, 11, 5)),
            [],
            activeStatus(10, 4, 0.8, 100, 100),
            activeStatus(11, 5, 0.9, 101, 107),
            activeStatus(10, 5, 0.8, 100, 105),
        )

        expect(report.ok).toBe(true)
        expect(report.summary.sessionFullFrameCopyCountDelta).toBe(0)
    })

    test("counts a first-interval copy when warmup is disabled", () => {
        const noWarmup = {
            ...specConfig,
            durationMs: 3_000,
            warmupMs: 0,
        }
        const first = metrics(0.8, 11, 1)
        const last = metrics(0.9, 12, 1)
        const report = analyze(
            noWarmup,
            [
                { receivedAtMs: 500, data: { ...first, timeline: { frame_token: 101 } } },
                { receivedAtMs: 1_500, data: { ...last, timeline: { frame_token: 102 } } },
                { receivedAtMs: 2_500, data: { ...last, timeline: { frame_token: 103 } } },
            ],
            [],
            activeStatus(10, 0, 0.8, 100, 100),
            activeStatus(12, 1, 0.9, 101, 103),
        )

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "session full-frame-copy count delta",
            ok: false,
            actual: 1,
            limit: 0,
        })
    })

    test("fails closed when required session telemetry is absent", () => {
        const before = activeStatus(10, 4, 0.8, 100, 100)
        const after = activeStatus(11, 4, 0.9, 101, 107)
        const inputStage = valueAt(after, ["session_performance", "input_stage"]) as JsonObject
        delete inputStage.cumulative_histogram
        expect(() =>
            analyze(
                specConfig,
                samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
                [],
                before,
                after,
            ),
        ).toThrow("Missing input-stage cumulative histogram")
    })

    test("rejects a steady window without new input samples", () => {
        const report = analyzeActive(metrics(0.8, 10, 4), metrics(0.9, 10, 4))

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "input-stage sample growth",
            ok: false,
            actual: 0,
            limit: ">= 1",
        })
    })

    test("does not count a warmup input sample as steady growth", () => {
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 11, 4), metrics(0.9, 11, 4)),
            [],
            activeStatus(10, 4, 0.8, 100, 100),
            activeStatus(11, 4, 0.9, 101, 107),
            activeStatus(11, 4, 0.9, 100, 105),
        )

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "input-stage sample growth",
            ok: false,
            actual: 0,
            limit: ">= 1",
        })
    })

    test("rejects an observation without a pre-warmup baseline", () => {
        const report = analyze(
            specConfig,
            [{ receivedAtMs: 6_000, data: metrics(0.9, 11, 4) }],
            [],
            activeStatus(10, 4, 0.8, 100, 100),
            activeStatus(11, 4, 0.9, 101, 107),
        )

        expect(report.ok).toBe(false)
        expect(report.checks[0]?.name).toBe("warmup baseline and steady metrics")
    })

    test("fails closed when a cumulative session counter regresses", () => {
        expect(() => analyzeActive(metrics(0.8, 11, 4), metrics(0.9, 10, 4))).toThrow(
            "Cumulative metric regressed: session_performance.input_stage.sample_count",
        )
    })

    test("fails closed when the full-frame copy counter regresses", () => {
        expect(() => analyzeActive(metrics(0.8, 10, 5), metrics(0.9, 11, 4))).toThrow(
            "Cumulative metric regressed: session_performance.full_frame_cpu_copies.count",
        )
    })

    test("keeps unordered WS counters out of authoritative REST deltas", () => {
        const report = analyzeActive(metrics(0.8, 10, 4), metrics(0.9, 11, 4), [
            { receivedAtMs: 5_250, data: metrics(0.9, 9, 3) },
        ])

        expect(report.ok).toBe(true)
        expect(report.summary.inputSampleCountDelta).toBe(1)
        expect(report.summary.sessionFullFrameCopyCountDelta).toBe(0)
    })

    test("rejects a truncated metrics observation", () => {
        const report = analyze(
            { ...specConfig, durationMs: 60_000 },
            samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
            [],
            activeStatus(10, 4, 0.8, 100, 100),
            activeStatus(11, 4, 0.9, 101, 160),
        )

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "observation window coverage ms",
            ok: false,
            actual: 6_000,
            limit: ">= 58000",
        })
    })

    test("does not shorten acceptance when the warmup checkpoint responds late", () => {
        const first = metrics(0.8, 10, 4)
        const last = metrics(0.9, 11, 4)
        const report = analyze(
            { ...specConfig, durationMs: 60_000 },
            [
                { receivedAtMs: 4_000, data: { ...first, timeline: { frame_token: 100 } } },
                { receivedAtMs: 59_000, data: { ...last, timeline: { frame_token: 101 } } },
                { receivedAtMs: 60_000, data: { ...last, timeline: { frame_token: 102 } } },
            ],
            [],
            activeStatus(10, 4, 0.8, 100, 100),
            activeStatus(11, 4, 0.9, 101, 160),
            activeStatus(10, 4, 0.8, 100, 105),
            58_000,
        )

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "observation window coverage ms",
            ok: false,
            actual: 60_000,
            limit: ">= 111000",
        })
        expect(report.checks).toContainEqual({
            name: "steady metrics samples",
            ok: false,
            actual: 2,
            limit: ">= 54",
        })
    })

    test("seals the final copy interval from REST status", () => {
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
            [],
            activeStatus(10, 4, 0.8, 100, 100),
            activeStatus(12, 5, 0.9, 101, 107),
        )

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "session full-frame-copy count delta",
            ok: false,
            actual: 1,
            limit: 0,
        })
    })

    test("seals the final input latency interval from REST status", () => {
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
            [],
            activeStatus(10, 4, 0.8, 100, 100),
            activeStatus(12, 4, 1.01, 101, 107),
        )

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "input-stage p95 ms",
            ok: false,
            actual: 1.1,
            limit: 1,
        })
    })

    test("isolates observation latency from lifetime history", () => {
        const before = activeStatus(100_000, 4, 0.1, 100, 100)
        const after = activeStatus(100_100, 4, 0.1, 101, 107)
        setCumulativeHistogram(before, [[1, 100_000]], 100)
        setCumulativeHistogram(
            after,
            [
                [1, 100_000],
                [11, 100],
            ],
            101,
        )
        const report = analyze(
            specConfig,
            samples(metrics(0.1, 100_000, 4), metrics(0.1, 100_100, 4)),
            [],
            before,
            after,
        )

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "input-stage p95 ms",
            ok: false,
            actual: 1.1,
            limit: 1,
        })
    })

    test("rejects a nonnative or inactive workload", () => {
        const before = activeStatus(10, 4, 0.8, 100, 100)
        const after = activeStatus(11, 4, 0.9, 101, 107)
        for (const status of [before, after]) {
            const screen = (valueAt(status, ["input", "sources"]) as JsonObject[])[0]
            if (screen) {
                screen.platform = { type: "macos_screen", telemetry: { publication_path: "cpu" } }
            }
        }
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
            [],
            before,
            after,
        )

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "native screen active",
            ok: false,
            actual: "inactive/inactive",
            limit: "active/active",
        })
    })

    test("starts workload identity checks after warmup", () => {
        const before = activeStatus(10, 4, 0.8, 90, 100)
        const baseline = activeStatus(10, 4, 0.8, 100, 105)
        const after = activeStatus(11, 4, 0.9, 101, 107)
        const beforeScreen = (valueAt(before, ["input", "sources"]) as JsonObject[])[0]
        if (beforeScreen) {
            beforeScreen.state = "stopped"
            beforeScreen.source_graph_generation = 8
        }
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
            [],
            before,
            after,
            baseline,
        )

        expect(report.ok).toBe(true)
    })

    test("rejects an inactive host-input source", () => {
        const before = activeStatus(10, 4, 0.8, 100, 100)
        const after = activeStatus(11, 4, 0.9, 101, 107)
        for (const status of [before, after]) {
            const interaction = (valueAt(status, ["input", "sources"]) as JsonObject[])[2]
            if (interaction) {
                interaction.state = "stopped"
            }
        }
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
            [],
            before,
            after,
        )

        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({
            name: "interaction input active",
            ok: false,
            actual: "inactive/inactive",
            limit: "active/active",
        })
    })

    test("rejects a stale native screen source", () => {
        const before = activeStatus(10, 4, 0.8, 100, 100)
        const after = activeStatus(11, 4, 0.9, 101, 107)
        for (const status of [before, after]) {
            const screen = (valueAt(status, ["input", "sources"]) as JsonObject[])[0]
            if (screen) {
                screen.freshness = "stale"
            }
        }
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
            [],
            before,
            after,
        )

        expect(report.ok).toBe(false)
        expect(report.checks.find((check) => check.name === "native screen active")?.ok).toBe(false)
    })

    test("rejects a native screen without freshness tracking", () => {
        const before = activeStatus(10, 4, 0.8, 100, 100)
        const after = activeStatus(11, 4, 0.9, 101, 107)
        for (const status of [before, after]) {
            const screen = (valueAt(status, ["input", "sources"]) as JsonObject[])[0]
            if (screen) {
                screen.freshness = "not_applicable"
            }
        }
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
            [],
            before,
            after,
        )

        expect(report.ok).toBe(false)
        expect(report.checks.find((check) => check.name === "native screen active")?.ok).toBe(false)
    })

    test("rejects a source graph replacement during acceptance", () => {
        const before = activeStatus(10, 4, 0.8, 100, 100)
        const after = activeStatus(11, 4, 0.9, 101, 107)
        const screen = (valueAt(after, ["input", "sources"]) as JsonObject[])[0]
        if (screen) {
            screen.source_graph_generation = 10
        }
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
            [],
            before,
            after,
        )

        expect(report.ok).toBe(false)
        expect(report.checks.find((check) => check.name === "native screen publication growth")?.ok).toBe(false)
    })

    test("rejects a daemon restart during acceptance", () => {
        const report = analyze(
            specConfig,
            samples(metrics(0.8, 10, 4), metrics(0.9, 11, 4)),
            [],
            activeStatus(10, 4, 0.8, 100, 100),
            activeStatus(11, 4, 0.9, 101, 2),
        )

        expect(report.ok).toBe(false)
        expect(report.checks.find((check) => check.name === "daemon session continuity")?.ok).toBe(false)
    })

    test("keeps the generic graphics soak cross-platform", () => {
        const genericConfig = { ...defaults, durationMs: 7_000 }
        const identity = { instance_id: "daemon-1" }
        const report = analyze(
            genericConfig,
            samples(metrics(0, 0, 0), metrics(0, 0, 0)),
            [],
            { identity, uptime_seconds: 100, configuredTargetFps: 60 },
            { identity, uptime_seconds: 107, configuredTargetFps: 60 },
        )

        expect(report.ok).toBe(true)
        expect(report.checks.some((check) => check.name === "native screen active")).toBe(false)
        expect(report.summary.maxInputP95Ms).toBeUndefined()
        expect(report.summary.inputSampleCountDelta).toBeUndefined()
        expect(report.summary.sessionFullFrameCopyCountDelta).toBeUndefined()
    })
})

function metricNumber(root: JsonObject, path: string[]): number {
    const value = valueAt(root, path)
    return typeof value === "number" ? value : 0
}

function valueAt(root: JsonObject, path: string[]): unknown {
    let current: unknown = root
    for (const part of path) {
        if (!current || typeof current !== "object" || Array.isArray(current)) {
            return undefined
        }
        current = (current as JsonObject)[part]
    }
    return current
}

describe("graphics soak integrity", () => {
    const before = { identity: { instance_id: "fixture" }, uptime_seconds: 100, configuredTargetFps: 60 }
    const after = { ...before, uptime_seconds: 107 }
    const generic = { ...defaults, durationMs: 7_000 }
    const baseline = metrics(0.8, 10, 0)
    const steady = metrics(0.9, 11, 0)

    test("includes zero delivery and uses the configured ceiling across tier drops", () => {
        const batch = samples(baseline, steady)
        batch[2]!.data.fps = { target: 20, ceiling: 60, delivered: 0 }
        const report = analyze(generic, batch, [], before, after)

        expect(report.ok).toBe(false)
        expect(report.summary.medianFps).toBe(30)
        expect(report.summary.zeroDeliverySamples).toBe(1)
        expect(report.summary.reducedTierSamples).toBe(1)
        expect(report.checks).toContainEqual({ name: "median fps", actual: 30, limit: ">= 45", ok: false })
    })

    test("rejects a run that only meets the lower adaptive tier budget", () => {
        const data = { ...steady, fps: { target: 30, delivered: 30, ceiling: 60 }, frame_time: { p95_ms: 29 } }
        const report = analyze(generic, samples(baseline, data), [], before, after)

        expect(report.ok).toBe(false)
        expect(report.checks.find((item) => item.name === "frame p95 ms")?.ok).toBe(false)
    })

    test("keeps the configured budget when frame admission lowers both target and ceiling", () => {
        const data = { ...steady, fps: { target: 45, delivered: 44.8, ceiling: 45 } }
        const report = analyze(generic, samples(baseline, data), [], before, after)
        expect(report.ok).toBe(false)
        expect(report.summary.ceilingFps).toBe(60)
        expect(report.summary.reducedCeilingSamples).toBe(2)

        const configured = { ...before, configuredTargetFps: 47 }
        const lower = analyze(generic, samples(data, data), [], configured, { ...configured, uptime_seconds: 107 })
        expect(lower.ok).toBe(true)
        expect(lower.summary.ceilingFps).toBe(45)
    })

    test("fails closed when a daemon drops a measured field", () => {
        const missingDelivery = { ...steady, fps: { actual: 60, ceiling: 60, target: 60 } }
        expect(() => analyze(generic, samples(baseline, missingDelivery), [], before, after)).toThrow("fps.delivered")
        expect(() => analyze(generic, samples(baseline, { ...steady, pacing: {} }), [], before, after))
            .toThrow("pacing.")
    })

    test("exposes a lost interval even when the sample count and tail look healthy", () => {
        const batch = [4_000, 5_100, 5_200, 8_100, 9_100].map((receivedAtMs) => ({ receivedAtMs, data: steady }))
        const report = analyze({ ...generic, durationMs: 10_000 }, batch, [], before, { ...after, uptime_seconds: 110 })
        expect(report.ok).toBe(false)
        expect(report.checks).toContainEqual({ name: "largest metrics gap ms", actual: 2_900, limit: 2_000, ok: false })
    })

    test("rejects a short generic observation", () => {
        const report = analyze(defaults, samples(baseline, steady), [], before, { ...after, uptime_seconds: 160 })
        expect(report.checks.find((item) => item.name === "steady metrics samples")?.ok).toBe(false)
        expect(report.checks.find((item) => item.name === "observation window coverage ms")?.ok).toBe(false)
    })

    test("counts transient rolling output errors and growth in the first steady sample", () => {
        const batch = samples(baseline, steady)
        const first = batch[1]!.data
        first.pacing = { ...(first.pacing as JsonObject), output_error_frames: 1 }
        first.effect_health = { ...(first.effect_health as JsonObject), servo_render_queue_wait_max_ms: 101 }
        const report = analyze(generic, batch, [], before, after)
        expect(report.ok).toBe(false)
        expect(report.summary.outputErrorFrames).toBe(1)
        expect(report.summary.servoQueueWaitMaxGrowthMs).toBe(101)
    })

    test("counts a fresh output error after warmup errors age out", () => {
        const batch = samples(baseline, steady)
        for (const index of [0, 2]) {
            const data = batch[index]!.data
            data.pacing = { ...(data.pacing as JsonObject), output_error_frames: 1 }
        }
        const report = analyze(generic, batch, [], before, after)
        expect(report.ok).toBe(false)
        expect(report.summary.outputErrorFrames).toBe(1)
    })

    test("rejects a counter that resets during the window", () => {
        const batch = samples(baseline, steady)
        const data = batch[1]!.data
        data.display_output = { ...(data.display_output as JsonObject), retry_attempts_total: 1 }
        expect(() => analyze(generic, batch, [], before, after)).toThrow("Cumulative metric regressed")
    })

    test("rejects a changed configured frame budget", () => {
        const changed = { ...after, configuredTargetFps: 45 }
        expect(() => analyze(generic, samples(baseline, steady), [], before, changed)).toThrow("Configured FPS changed")
    })

    test("rejects a daemon change even if uptime has increased", () => {
        const restarted = { ...after, identity: { instance_id: "new" } }
        const report = analyze(generic, samples(baseline, steady), [], before, restarted)
        expect(report.checks.find((item) => item.name === "daemon session continuity")?.ok).toBe(false)
    })
})

async function observeFixture(response?: string, restart = false) {
    let requests = 0
    let timer: ReturnType<typeof setInterval> | undefined
    const server = Bun.serve({
        hostname: "127.0.0.1",
        port: 0,
        fetch(request, server) {
            const path = new URL(request.url).pathname
            if (path === "/api/v1/ws" && server.upgrade(request)) return
            if (path === "/api/v1/config/keys/daemon.target_fps") {
                return Response.json({ data: { key: "daemon.target_fps", value: 60 } })
            }
            if (path !== "/api/v1/system") return new Response(null, { status: 404 })
            const end = requests++ > 0
            const { identity, configuredTargetFps: _, ...status } = activeStatus(end ? 11 : 10, 0, 0.9, end ? 110 : 100, 100)
            return Response.json({ data: { identity: end && restart ? { instance_id: "changed" } : identity, status } })
        },
        websocket: {
            message(socket, text) {
                const request = JSON.parse(text.toString())
                const topic = request.topics?.[0]
                if (
                    request.type !== "subscribe" ||
                    topic?.topic !== "metrics" ||
                    topic.config?.fps !== 10 ||
                    Object.keys(topic.config).length !== 1
                ) {
                    socket.send(JSON.stringify({ type: "error", code: "invalid_config", message: "expected fps: 10" }))
                    return
                }
                if (response) {
                    socket.send(response)
                    return
                }
                socket.send(JSON.stringify({ type: "subscribed", topics: [{ topic: "events" }, topic] }))
                let token = 100
                timer = setInterval(() => {
                    socket.send(JSON.stringify({ type: "metrics", data: metrics(0.9, ++token, 0) }))
                }, 100)
            },
        },
    })
    try {
        return await runSoak({ ...specConfig, daemon: server.url.origin, durationMs: 550, warmupMs: 0, intervalMs: 100 })
    } finally {
        clearInterval(timer)
        await server.stop(true)
    }
}

describe("graphics soak wire contract", () => {
    test("reads delivered FPS and the identity beside REST status through a real socket", async () => {
        const report = await observeFixture()
        expect(report.ok).toBe(true)
        expect(report.summary.medianFps).toBe(60)
        expect(report.summary.daemonRssPeakMb).toBe(125.5)
        expect(report.sampleCount).toBeGreaterThanOrEqual(4)
    })

    test("catches a changed REST instance through the transport", async () => {
        const report = await observeFixture(undefined, true)
        expect(report.checks.find((item) => item.name === "daemon session continuity")?.ok).toBe(false)
    })

    test("surfaces protocol errors immediately", async () => {
        const error = JSON.stringify({ type: "error", code: "invalid_config", message: "bad interval" })
        await expect(observeFixture(error)).rejects.toThrow("invalid_config: bad interval")
        await expect(observeFixture("not-json")).rejects.toThrow("JSON")
        await expect(observeFixture('{"type":"subscribed","topics":[]}')).rejects.toThrow("metrics")
    })

    test("validates the requested cadence before contacting the daemon", async () => {
        for (const intervalMs of [99, 10_001]) {
            await expect(runSoak({ ...defaults, daemon: "invalid", intervalMs })).rejects.toThrow("--interval-ms")
        }
    })
})
