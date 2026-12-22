//! SVG-based performance visualization primitives for the dashboard.
//!
//! Pure inline SVG — no external charting deps. Every component accepts a
//! Leptos `Signal` so charts re-render cheaply when telemetry updates.

use leptos::prelude::*;

// ── Sparkline ────────────────────────────────────────────────────────

/// Tiny inline time-series chart. Draws a smooth polyline + soft area fill.
/// Automatically scales to the min/max of the supplied samples.
#[component]
pub fn Sparkline(
    /// Raw samples — oldest first.
    #[prop(into)]
    values: Signal<Vec<f64>>,
    /// Stroke color (CSS color expression).
    #[prop(default = "var(--color-cyan)")]
    stroke: &'static str,
    /// Whether to render a soft area fill under the line.
    #[prop(default = true)]
    fill: bool,
    /// Optional dashed horizontal reference line in data-space.
    #[prop(default = None)]
    baseline: Option<f64>,
    /// Accessible label for screen readers. When empty, the SVG is hidden from
    /// the accessibility tree (decorative context).
    #[prop(default = "")]
    aria_label: &'static str,
    /// Optional extra Tailwind classes for the wrapping svg element.
    #[prop(default = "")]
    class: &'static str,
) -> impl IntoView {
    const W: f64 = 200.0;
    const H: f64 = 48.0;
    const PAD_X: f64 = 5.0;
    const PAD_Y: f64 = 3.0;

    let geometry = Memo::new(move |_| {
        let vs = values.get();
        if vs.len() < 2 {
            return None;
        }
        let n = vs.len();
        let (mut lo, mut hi) = vs
            .iter()
            .copied()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
                (a.min(v), b.max(v))
            });
        if let Some(b) = baseline {
            lo = lo.min(b);
            hi = hi.max(b);
        }
        if !lo.is_finite() || !hi.is_finite() {
            return None;
        }
        let range = (hi - lo).max(1e-9);
        let draw_w = W - PAD_X * 2.0;
        let project_x = |i: usize| -> f64 { PAD_X + (i as f64 / (n - 1).max(1) as f64) * draw_w };
        let project_y = |v: f64| -> f64 {
            let t = (v - lo) / range;
            H - PAD_Y - t * (H - PAD_Y * 2.0)
        };

        let mut line = String::with_capacity(n * 12);
        for (i, v) in vs.iter().enumerate() {
            let x = project_x(i);
            let y = project_y(*v);
            if i == 0 {
                line.push_str(&format!("M{x:.1},{y:.1}"));
            } else {
                line.push_str(&format!(" L{x:.1},{y:.1}"));
            }
        }
        let mut area = line.clone();
        area.push_str(&format!(" L{:.1},{:.1}", project_x(n - 1), H));
        area.push_str(&format!(" L{PAD_X},{H} Z"));

        let baseline_y = baseline.map(project_y);

        Some((line, area, baseline_y))
    });

    view! {
        <svg
            class=format!("block w-full h-full {class}")
            viewBox=format!("0 0 {W} {H}")
            preserveAspectRatio="none"
            role={(!aria_label.is_empty()).then_some("img")}
            aria-label={(!aria_label.is_empty()).then_some(aria_label)}
            aria-hidden={aria_label.is_empty().then_some("true")}
        >
            {move || geometry.get().map(|(line, area, baseline_y)| {
                view! {
                    {fill.then(|| view! {
                        <path d=area.clone() fill=stroke fill-opacity="0.14" />
                    })}
                    {baseline_y.map(|y| view! {
                        <line
                            x1="0"
                            y1=format!("{y:.1}")
                            x2=format!("{W}")
                            y2=format!("{y:.1}")
                            stroke="var(--color-edge-default)"
                            stroke-width="0.8"
                            stroke-dasharray="2 3"
                            opacity="0.55"
                        />
                    })}
                    <path
                        d=line
                        fill="none"
                        stroke=stroke
                        stroke-width="1.5"
                        // The chart stretches to its box; the line must not.
                        vector-effect="non-scaling-stroke"
                        stroke-linecap="round"
                        stroke-linejoin="round"
                    />
                }
            })}
        </svg>
    }
}

// ── Stacked horizontal bar ───────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct StackSegment {
    pub label: &'static str,
    pub value: f64,
    pub color: &'static str,
}

/// A horizontal stacked bar — segments sized proportionally to their value.
/// Includes a floating label row underneath showing values.
///
/// The DOM skeleton is stable: slots are keyed by index and only created
/// or destroyed when the segment *count* changes (effectively never —
/// callers feed a fixed phase list). Per-tick telemetry updates only
/// re-patch each slot's style/title/value strings through indexed memos.
#[component]
pub fn StackedBar(
    #[prop(into)] segments: Signal<Vec<StackSegment>>,
    /// Optional explicit total; defaults to sum of segment values.
    #[prop(default = None)]
    total_override: Option<f64>,
    /// Height of the bar in pixels.
    #[prop(default = 28)]
    height: u32,
) -> impl IntoView {
    let placed = Memo::new(move |_| {
        let segs = segments.get();
        let sum: f64 = segs.iter().map(|s| s.value.max(0.0)).sum();
        let total = total_override.filter(|t| *t > 0.0).unwrap_or(sum).max(1e-6);
        let mut cursor = 0.0_f64;
        segs.into_iter()
            .map(|seg| {
                let w = (seg.value.max(0.0) / total) * 100.0;
                let start = cursor;
                cursor += w;
                (seg, start, w)
            })
            .collect::<Vec<(StackSegment, f64, f64)>>()
    });
    let slot_count = Memo::new(move |_| placed.with(Vec::len));

    view! {
        <div class="space-y-2" style="contain: layout paint">
            <div
                class="relative w-full rounded-md overflow-hidden bg-surface-overlay/40 border border-edge-subtle"
                style=format!("height: {height}px")
            >
                <For
                    each=move || 0..slot_count.get()
                    key=|index| *index
                    children=move |index| {
                        let slot_style = Memo::new(move |_| {
                            placed.with(|slots| {
                                slots.get(index).map_or_else(String::new, |(seg, start, width)| {
                                    let color = seg.color;
                                    format!(
                                        "left: {start:.3}%; width: {width:.3}%; background: {color}"
                                    )
                                })
                            })
                        });
                        let slot_title = Memo::new(move |_| {
                            placed.with(|slots| {
                                slots.get(index).map_or_else(String::new, |(seg, _, _)| {
                                    format!("{}: {:.2} ms", seg.label, seg.value)
                                })
                            })
                        });
                        view! {
                            <div
                                class="absolute top-0 bottom-0 group"
                                style=move || slot_style.get()
                                title=move || slot_title.get()
                            >
                                <div
                                    class="absolute inset-y-0 right-0 w-px"
                                    style="background: rgba(0, 0, 0, 0.35)"
                                />
                            </div>
                        }
                    }
                />
            </div>
            <div class="grid grid-cols-[repeat(auto-fill,minmax(7.5rem,1fr))] gap-x-2 gap-y-2">
                <For
                    each=move || 0..slot_count.get()
                    key=|index| *index
                    children=move |index| {
                        // Label + color are fixed per slot; only the value
                        // text changes per tick, so split the memos.
                        let slot_meta = Memo::new(move |_| {
                            placed.with(|slots| {
                                slots.get(index).map(|(seg, _, _)| (seg.label, seg.color))
                            })
                        });
                        let slot_value = Memo::new(move |_| {
                            placed.with(|slots| {
                                slots.get(index).map_or(0.0, |(seg, _, _)| seg.value)
                            })
                        });
                        view! {
                            <div class="flex items-center gap-1.5 min-w-0">
                                <span
                                    class="w-2 h-2 rounded-sm shrink-0"
                                    style=move || {
                                        slot_meta.get().map_or_else(String::new, |(_, color)| {
                                            format!("background: {color}")
                                        })
                                    }
                                />
                                <div class="min-w-0 flex-1">
                                    <div class="text-caption text-fg-tertiary truncate">
                                        {move || slot_meta.get().map(|(label, _)| label)}
                                    </div>
                                    <div class="text-caption tabular-nums text-fg-secondary">
                                        {move || format!("{:.2} ms", slot_value.get())}
                                    </div>
                                </div>
                            </div>
                        }
                    }
                />
            </div>
        </div>
    }
}

// ── Phase waterfall (rolling history of frame phase durations) ──────

/// A single frame's phase-breakdown durations in milliseconds. Captured
/// each metrics tick and pushed into a ring buffer so the waterfall has
/// history to render.
///
/// `deferred_sample` and `preview_advance` are the two stages the daemon
/// measures separately because the milestone timeline bills both to the
/// sampler: the previous frame's deferred zone readback and the GPU preview
/// submit. Both are carved out of `sample` so that bar shows only the time
/// the sampler itself spent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhaseFrame {
    pub input: f32,
    pub deferred_sample: f32,
    pub producer: f32,
    pub compose: f32,
    pub preview_advance: f32,
    pub sample: f32,
    pub output: f32,
    pub publish: f32,
    pub overhead: f32,
}

impl PhaseFrame {
    #[inline]
    pub fn total(self) -> f32 {
        self.input
            + self.deferred_sample
            + self.producer
            + self.compose
            + self.preview_advance
            + self.sample
            + self.output
            + self.publish
            + self.overhead
    }
}

// Ordering here defines bottom→top stacking in the waterfall columns and
// is aligned with the frame steps panel's legend colors. The two
// carved-out stages take the hues left free by their neighbours: amber
// between cyan input and purple producer, info blue between the coral and
// pink of compose and sample.
const PHASES: [(&str, &str); 9] = [
    ("Input", "#80ffea"),         // cyan
    ("Late readback", "#ffb86c"), // amber
    ("Effects", "#e135ff"),       // electric purple
    ("Blend", "#ff6ac1"),         // coral
    ("Preview", "#82aaff"),       // info blue
    ("Map to LEDs", "#ff99ff"),   // pink
    ("Send", "#f1fa8c"),          // yellow
    ("Publish", "#50fa7b"),       // green
    ("Other", "#8b85a0"),         // muted lavender
];

/// Shared per-tick geometry for the waterfall: vertical scale, budget
/// line placement, and whether the budget line is in view.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WaterfallScale {
    scale: f32,
    budget: f32,
    budget_in_range: bool,
    budget_y_pct: f32,
}

/// Compute the waterfall's vertical scale from the tallest column and the
/// frame budget. Scale to data with a 0.2ms floor so sub-millisecond
/// frames still read on screen; extend to include budget only when we're
/// actually pushing it.
fn waterfall_scale(max_total: f32, budget: f32) -> WaterfallScale {
    let data_scale = (max_total * 1.25).max(0.2);
    let scale = if max_total >= budget * 0.5 {
        data_scale.max(budget * 1.05)
    } else {
        data_scale
    };
    let budget_in_range = budget <= scale * 1.02;
    let budget_y_pct = if budget_in_range {
        100.0 - (budget / scale * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    WaterfallScale {
        scale,
        budget,
        budget_in_range,
        budget_y_pct,
    }
}

/// Pre-formatted style strings for one waterfall column — the column
/// container plus its nine phase segments (bottom→top, [`PHASES`]
/// order). Zero-duration phases keep an empty style string: a zero-height
/// absolutely-positioned div paints nothing, exactly like the segment not
/// being rendered at all.
#[derive(Clone, Debug, Default, PartialEq)]
struct WaterfallColumnStyles {
    container: String,
    title: String,
    segments: [String; 9],
}

fn waterfall_column_styles(
    frame: PhaseFrame,
    index: usize,
    count: usize,
    scale: f32,
) -> WaterfallColumnStyles {
    let total = frame.total().max(1e-6);
    let col_h_pct = (frame.total() / scale * 100.0).clamp(0.0, 100.0);
    // Older frames fade subtly so the eye tracks newest data
    let age_opacity = 0.45 + 0.55 * (index as f32 / count.max(1) as f32);

    let segs: [f32; 9] = [
        frame.input,
        frame.deferred_sample,
        frame.producer,
        frame.compose,
        frame.preview_advance,
        frame.sample,
        frame.output,
        frame.publish,
        frame.overhead,
    ];

    let mut cursor = 0.0_f32;
    let mut segments: [String; 9] = Default::default();
    for (phase_idx, v) in segs.iter().enumerate() {
        if *v <= 0.0 {
            continue;
        }
        let seg_h_pct = (v / total * 100.0).clamp(0.0, 100.0);
        let bottom_pct = cursor;
        cursor += seg_h_pct;
        let (_, color) = PHASES[phase_idx];
        segments[phase_idx] =
            format!("bottom: {bottom_pct:.2}%; height: {seg_h_pct:.2}%; background: {color}");
    }

    let mut title = format!("{:.1} ms", frame.total());
    for ((label, _), value) in PHASES.iter().zip(segs) {
        if value > 0.0 {
            title.push_str(&format!(", {} {value:.1}", label.to_lowercase()));
        }
    }

    WaterfallColumnStyles {
        container: format!("height: {col_h_pct:.2}%; opacity: {age_opacity:.2};"),
        title,
        segments,
    }
}

/// Rolling stacked-column waterfall of frame phase timings. Newest sample
/// sits on the right and the view scrolls left as frames arrive. Auto-
/// scales to the tallest column in view, with a budget line that only
/// renders when it's within range.
///
/// The DOM skeleton is stable: column slots (each with seven segment
/// divs) are keyed by ring-buffer index and only created while the buffer
/// fills; once full, every metrics tick re-patches per-slot style strings
/// through indexed memos instead of rebuilding ~60×7 nodes.
#[component]
pub fn PhaseWaterfall(
    #[prop(into)] frames: Signal<Vec<PhaseFrame>>,
    #[prop(into)] budget_ms: Signal<f64>,
    #[prop(default = 128)] height: u32,
) -> impl IntoView {
    let scale_info = Memo::new(move |_| {
        let budget = budget_ms.get().max(0.1) as f32;
        let max_total = frames.with(|fs| fs.iter().map(|f| f.total()).fold(0.0_f32, f32::max));
        waterfall_scale(max_total, budget)
    });
    let column_count = Memo::new(move |_| frames.with(Vec::len));

    view! {
        <div class="space-y-2" style="contain: layout paint">
            <div
                class="relative w-full rounded-md bg-surface-overlay/30 border border-edge-subtle/40 overflow-hidden"
                style=format!("height: {height}px")
            >
                // Subtle horizontal grid — 25 / 50 / 75% reference lines
                <div class="absolute inset-x-0 top-1/4 h-px bg-edge-subtle/20 pointer-events-none" />
                <div class="absolute inset-x-0 top-1/2 h-px bg-edge-subtle/20 pointer-events-none" />
                <div class="absolute inset-x-0 top-3/4 h-px bg-edge-subtle/20 pointer-events-none" />

                // Budget reference line
                <Show when=move || scale_info.with(|s| s.budget_in_range)>
                    <div
                        class="absolute inset-x-0 h-px pointer-events-none"
                        style=move || {
                            let budget_y_pct = scale_info.with(|s| s.budget_y_pct);
                            format!(
                                "top: {budget_y_pct:.2}%; \
                                 background: repeating-linear-gradient(to right, var(--color-status-warning) 0 4px, transparent 4px 8px); \
                                 opacity: 0.55"
                            )
                        }
                    />
                </Show>

                // Columns — flex so they share width evenly
                <div class="absolute inset-0 flex items-end gap-[1px] px-1 pb-0.5">
                    <For
                        each=move || 0..column_count.get()
                        key=|index| *index
                        children=move |index| {
                            let column = Memo::new(move |_| {
                                let scale = scale_info.with(|s| s.scale);
                                let count = column_count.get();
                                frames.with(|fs| {
                                    fs.get(index).copied().map_or_else(
                                        WaterfallColumnStyles::default,
                                        |frame| waterfall_column_styles(frame, index, count, scale),
                                    )
                                })
                            });
                            view! {
                                <div
                                    class="flex-1 relative min-w-0"
                                    style=move || column.with(|c| c.container.clone())
                                    title=move || column.with(|c| c.title.clone())
                                >
                                    {(0..PHASES.len()).map(|phase_idx| view! {
                                        <div
                                            class="absolute inset-x-0"
                                            style=move || column.with(|c| c.segments[phase_idx].clone())
                                        />
                                    }).collect_view()}
                                </div>
                            }
                        }
                    />
                </div>

                // Scale label (top-left) + budget annotation (top-right)
                <div class="absolute top-1 left-2 right-2 flex items-center justify-between pointer-events-none text-micro tabular-nums text-fg-tertiary">
                    <span>{move || scale_info.with(|s| format!("{:.1} ms", s.scale))}</span>
                    <span>{move || scale_info.with(|s| format!("Up to {:.1} ms on target", s.budget))}</span>
                </div>
            </div>

            // Phase legend row — dots + labels (fully static)
            <div class="flex items-center flex-wrap gap-x-3 gap-y-1 text-caption text-fg-tertiary">
                {PHASES.map(|(label, color)| view! {
                    <div class="flex items-center gap-1.5">
                        <span class="h-2 w-2 rounded-sm" style=format!("background: {color}") />
                        <span>{label}</span>
                    </div>
                }).collect_view()}
            </div>
        </div>
    }
}

// ── Distribution bar (percentile markers) ────────────────────────────

/// Shared per-tick geometry for the distribution bars: horizontal scale
/// and budget-line placement.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DistributionScale {
    scale: f64,
    budget_in_range: bool,
    budget_pct: f64,
}

/// The columns of a named reading: its label, a bar or line, and its value.
/// In the narrowest panels the label and value give the bar their spare room.
pub const READING_ROW: &str = "grid grid-cols-[5.5rem_minmax(0,1fr)_3rem] items-center gap-2 text-caption \
     @[22rem]:grid-cols-[8.5rem_1fr_4rem] @[22rem]:gap-3";

/// One percentile row — a label, a bar with the target marked on it, and the
/// value. The skeleton is static, so per-tick updates only re-patch strings.
#[component]
fn DistributionMarker(
    label: &'static str,
    #[prop(into)] value: Signal<f64>,
    scale_info: Memo<DistributionScale>,
) -> impl IntoView {
    let fill = Memo::new(move |_| {
        let share = scale_info.with(|s| (value.get() / s.scale).clamp(0.0, 1.0));
        format!("scaleX({share:.4})")
    });

    view! {
        <div class=READING_ROW>
            <span class="truncate text-fg-secondary">{label}</span>
            <div class="relative h-1.5 rounded-full bg-surface-active">
                <div
                    class="absolute inset-0 origin-left rounded-full bg-accent transition-transform duration-300 will-change-transform"
                    style:transform=move || fill.get()
                />
                <Show when=move || scale_info.with(|s| s.budget_in_range)>
                    <div
                        class="absolute -inset-y-1 w-0.5 bg-status-warning"
                        style:left=move || format!("{:.2}%", scale_info.with(|s| s.budget_pct))
                    />
                </Show>
            </div>
            <span class="text-right tabular-nums text-fg-primary">
                {move || format!("{:.1} ms", value.get())}
            </span>
        </div>
    }
}

/// Horizontal bars for the average, 95th and 99th percentile, and longest
/// frame. Auto-scales to the longest, so sub-millisecond data remains
/// readable. The budget line is only drawn when it falls inside the zoomed
/// range.
///
/// The four marker rows are a fixed DOM skeleton; each metrics tick only
/// updates the fill transform, budget tick position, and value text.
#[component]
pub fn DistributionBar(
    #[prop(into)] avg: Signal<f64>,
    #[prop(into)] p95: Signal<f64>,
    #[prop(into)] p99: Signal<f64>,
    #[prop(into)] max: Signal<f64>,
    #[prop(into)] budget: Signal<f64>,
) -> impl IntoView {
    let scale_info = Memo::new(move |_| {
        let a = avg.get();
        let b95 = p95.get();
        let b99 = p99.get();
        let mx = max.get();
        let bg = budget.get().max(0.1);

        // Scale to the largest percentile with headroom. Floor at 0.2ms
        // so sub-millisecond data doesn't hug the left edge.
        let data_max = mx.max(b99).max(b95).max(a);
        let data_scale = (data_max * 1.25).max(0.2);
        // Only extend to include budget if we're actually pushing it.
        let scale = if data_max >= bg * 0.5 {
            data_scale.max(bg * 1.05)
        } else {
            data_scale
        };
        let budget_in_range = bg <= scale * 1.02;
        let budget_pct = (bg / scale * 100.0).clamp(0.0, 100.0);
        DistributionScale {
            scale,
            budget_in_range,
            budget_pct,
        }
    });

    view! {
        <div class="space-y-3">
            <DistributionMarker label="Average" value=avg scale_info=scale_info />
            <DistributionMarker label="Slowest 5%" value=p95 scale_info=scale_info />
            <DistributionMarker label="Slowest 1%" value=p99 scale_info=scale_info />
            <DistributionMarker label="Longest" value=max scale_info=scale_info />
        </div>
    }
}

// ── Hit-rate progress bar ────────────────────────────────────────────

/// Horizontal mini bar for cache/reuse hit rates, with its percentage.
#[component]
pub fn HitRateBar(
    label: &'static str,
    #[prop(into)] value: Signal<u32>,
    #[prop(into)] total: Signal<u32>,
) -> impl IntoView {
    let share = Memo::new(move |_| {
        let total = f64::from(total.get());
        if total <= 0.0 {
            0.0
        } else {
            (f64::from(value.get()) / total).clamp(0.0, 1.0)
        }
    });

    view! {
        <div class=READING_ROW>
            <span class="truncate text-fg-secondary">{label}</span>
            <div class="relative h-1.5 overflow-hidden rounded-full bg-surface-active">
                <div
                    class="absolute inset-0 origin-left rounded-full bg-accent transition-transform duration-500 will-change-transform"
                    style:transform=move || format!("scaleX({:.4})", share.get())
                />
            </div>
            <span class="text-right tabular-nums text-fg-primary">
                {move || format!("{:.0}%", share.get() * 100.0)}
            </span>
        </div>
    }
}
