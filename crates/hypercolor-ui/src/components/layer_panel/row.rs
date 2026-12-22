//! A single layer card — the unit of the layer inspector.
//!
//! The card leads with the layer's identity, then its compositing
//! controls (blend and opacity), then the source's own controls —
//! an effect's parameters or a media clip's playback — and finally the
//! transform/color disclosure. With one layer in the stack the reorder
//! affordances are suppressed: a single layer has nowhere to move.
//!
//! A layer that is the bottom of a screen's stack carries how that stack
//! meets what is behind the screen: its blend and amount read in a face's
//! words, with the one-tap looks beside them.
//!
//! Under the name the card says what the layer applies to, when its host
//! can show that: "Whole zone" in plain text, a chip naming its outputs,
//! or a warning once they have all left the zone. Each opens the target
//! editor. Hovering the identity lights the layer's outputs on the host's
//! canvas, and the card answers the canvas pointer the same way.
//!
//! In a long list a card folds to that identity and how it blends; its
//! name opens it.

use std::collections::{HashMap, HashSet};

use hypercolor_types::event::LayerHealth;
use hypercolor_types::layer::{
    BlendMode, LayerAdjust, LayerSource, LayerTransform, SceneLayer, SceneLayerId,
};
use leptos::prelude::*;
use leptos_icons::Icon;

use super::controls::{EffectControlsSection, MediaPlaybackSection};
use super::scope::{
    TargetWords, hover_outputs, names_output, offers_targets, outputs_detail, stands_back,
    target_words,
};
use super::source::{blend_options, blend_value, fit_options, fit_value, parse_blend, parse_fit};
use super::{
    LayerTargetHost, LayerWrites, TargetSubject, delete_layer, reorder_layer, update_layer,
};
use crate::components::locked_edits::LockedEdits;
use crate::components::silk_select::SilkSelect;
use crate::components::value_slider::{ValueFormat, ValueRange, ValueSlider};
use crate::face_blend::{
    FACE_BLEND_PRESETS, face_blend_option, face_blend_select_options, face_blend_value,
    parse_face_blend,
};
use crate::icons::*;
use crate::pointer_gesture::listener_element;
use crate::{api, toasts};

/// A layer that is the bottom of a screen's stack: its blend and amount
/// are how the whole stack meets what is behind the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Backdrop {
    /// A display whose stored zone holds that blend and amount apart from
    /// the layer, with what it holds. `None` when they are the layer's
    /// own.
    pub display: Option<DisplayComposition>,
    /// Nothing can write that blend and amount as the stack stands, so
    /// the row offers neither.
    pub fixed: bool,
}

/// How a display's stored zone meets what is behind it.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayComposition {
    pub device_id: String,
    pub blend: BlendMode,
    pub opacity: f32,
}

/// What a row says its layer applies to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RowTarget {
    words: TargetWords,
    /// Every output by its full name, for the tooltip.
    detail: String,
}

/// A disclosure's chevron, which turns down while its `details` is open.
const DISCLOSURE_CHEVRON: &str =
    "flex shrink-0 transition-transform duration-150 group-open/disclosure:rotate-90";

/// The dark pill a layer's target shows in.
const TARGET_CHIP: &str = "group/target inline-flex min-w-0 max-w-[13rem] min-h-6 items-center gap-1 rounded-full border \
     border-edge-subtle bg-surface-overlay pl-1.5 pr-1 text-caption font-medium \
     text-fg-secondary transition-colors hover:border-accent-muted hover:text-fg-primary";

/// Icon, accent RGB triplet, and kind word for a layer source — the
/// header chip's vocabulary. Never an internal enum name (§4).
#[must_use]
pub fn source_meta(source: &LayerSource) -> (icondata_core::Icon, &'static str, &'static str) {
    match source {
        LayerSource::Effect { .. } => (LuZap, "225, 53, 255", "Effect"),
        LayerSource::Media { .. } => (LuFolder, "128, 255, 234", "Media"),
        LayerSource::ScreenRegion { .. } => (LuMonitor, "241, 250, 140", "Screen capture"),
        LayerSource::WebViewport { .. } => (LuGlobe, "130, 170, 255", "Web page"),
        LayerSource::ColorFill { .. } => (LuPalette, "255, 106, 193", "Color"),
    }
}

/// The display title for a layer: the user's typed name, else the
/// resolved content name (effect / media), else the kind word.
#[must_use]
pub fn layer_title(
    layer: &SceneLayer,
    media_names: &HashMap<String, String>,
    effect_names: &HashMap<String, String>,
    kind_word: &str,
) -> String {
    if let Some(name) = layer.name.as_ref().filter(|name| !name.trim().is_empty()) {
        return name.clone();
    }
    match &layer.source {
        LayerSource::Effect { effect_id, .. } => effect_names
            .get(&effect_id.to_string())
            .cloned()
            .unwrap_or_else(|| kind_word.to_owned()),
        LayerSource::Media { asset_id, .. } => media_names
            .get(&asset_id.to_string())
            .cloned()
            .unwrap_or_else(|| kind_word.to_owned()),
        LayerSource::WebViewport { url, .. } => url.clone(),
        LayerSource::ScreenRegion { .. } | LayerSource::ColorFill { .. } => kind_word.to_owned(),
    }
}

/// The label beside one of a layer's own sliders.
pub(super) const SLIDER_LABEL: &str =
    "min-w-[64px] shrink-0 select-none truncate text-xs font-medium text-fg-secondary";

/// `layer` with everything its Transform & Color disclosure shows back at
/// its default: fit, brightness, saturation, tint and scale. What the
/// disclosure does not show is left as it is.
#[must_use]
pub fn unshaped(mut layer: SceneLayer) -> SceneLayer {
    let (adjust, transform) = (LayerAdjust::default(), LayerTransform::default());
    layer.adjust.brightness = adjust.brightness;
    layer.adjust.saturation = adjust.saturation;
    layer.adjust.tint_strength = adjust.tint_strength;
    layer.transform.fit = transform.fit;
    layer.transform.scale = transform.scale;
    layer
}

/// Whether a press on a section's summary is about to open the section.
///
/// Read from the press because `toggle` comes after it: a layer folded right
/// away takes the section off the page first, and it would come back closed.
fn press_opens(press: &web_sys::MouseEvent) -> bool {
    event_target::<web_sys::Element>(press)
        .closest("details")
        .ok()
        .flatten()
        .is_some_and(|section| !section.has_attribute("open"))
}

/// One layer in the stack: identity, ordering controls, blend/opacity,
/// the source's own controls, and a transform/color disclosure.
#[component]
pub fn LayerRow(
    zone_id: String,
    layer: Signal<SceneLayer>,
    fence: Signal<crate::api::Fence>,
    media_names: Memo<HashMap<String, String>>,
    effect_names: Memo<HashMap<String, String>>,
    effect_cache: super::LayerEffectCache,
    expanded: bool,
    on_disclosure: Callback<bool>,
    #[prop(into)] health: Signal<Option<LayerHealth>>,
    writes: LayerWrites,
    /// The host's outputs and canvas, when it shows what a layer applies
    /// to.
    #[prop(into)]
    targets: Signal<Option<LayerTargetHost>>,
    /// The layers this one is ordered among, bottom first: the whole
    /// stack, or the part of it listed beside this row.
    #[prop(into)]
    group: Signal<Vec<SceneLayerId>>,
    /// Set while the layer is the bottom of a screen's stack.
    #[prop(optional, into)]
    backdrop: Signal<Option<Backdrop>>,
    /// The layer plays on screens alone: an effect there is a face.
    #[prop(optional)]
    on_screen: bool,
    /// Offer to copy the layer onto its screens in every scene.
    #[prop(optional_no_strip)]
    on_copy: Option<Callback<String>>,
    /// Asked first when the row is removed: a host that shows the layer
    /// for some of its outputs takes those out of it and answers `true`,
    /// and the layer is not deleted.
    #[prop(optional_no_strip)]
    on_remove: Option<Callback<String, bool>>,
    /// What the remove button says when it will not delete the layer.
    #[prop(optional_no_strip)]
    remove_title: Option<Signal<Option<String>>>,
    /// Whether a screen row's blend disclosure starts open, and where it
    /// reports being opened or closed.
    #[prop(optional)]
    blend_open: bool,
    #[prop(optional_no_strip)] on_blend_disclosure: Option<Callback<bool>>,
    /// Whether the list is long enough for its rows to fold.
    #[prop(optional, into)]
    folds: Signal<bool>,
    /// Whether the row starts open in a list that folds, and where it
    /// reports being opened or folded.
    #[prop(optional)]
    open: bool,
    #[prop(optional_no_strip)] on_open: Option<Callback<bool>>,
) -> impl IntoView {
    let unfolded = RwSignal::new(open);
    // Folding the row takes its disclosures away; they come back as left.
    let blend_shown = StoredValue::new(blend_open);
    let shape_shown = StoredValue::new(expanded);
    let shows_body = Memo::new(move |_| !folds.get() || unfolded.get());
    let toggle_row = move || {
        let open = !unfolded.get_untracked();
        unfolded.set(open);
        if let Some(report) = on_open {
            report.run(open);
        }
    };
    let initial = layer.get_untracked();
    let on_layers_mutated = writes.mutated;
    // Why the layer can't be changed, when it can't. What only reads it
    // stays: its values, its disclosures, and copying it elsewhere.
    let terms = Memo::new({
        let zone_id = zone_id.clone();
        move |_| writes.terms(&zone_id)
    });
    let refusal = Memo::new(move |_| terms.with(|terms| terms.refusal.clone()));
    let locked = move || refusal.with(Option::is_some);
    let remove_words = move || {
        remove_title
            .and_then(|title| title.get())
            .unwrap_or_else(|| "Delete layer".to_owned())
    };
    let (icon, accent_rgb, kind_word) = source_meta(&initial.source);
    let is_face = on_screen && matches!(initial.source, LayerSource::Effect { .. });
    let kind_word = if is_face { "Face" } else { kind_word };
    let icon = if is_face { LuMonitor } else { icon };
    let title = Memo::new(move |_| {
        layer_title(
            &layer.get(),
            &media_names.get(),
            &effect_names.get(),
            kind_word,
        )
    });

    // What the layer applies to. A zone with nothing to choose between
    // says nothing, unless the layer is limited anyway.
    let target = Memo::new(move |_| {
        let host = targets.get()?;
        let scope = layer.with(|layer| layer.scope.clone());
        host.outputs.with(|outputs| {
            if scope.is_none() && !offers_targets(outputs) {
                return None;
            }
            let ids: HashSet<&str> = scope
                .iter()
                .flat_map(|scope| scope.outputs.iter().map(String::as_str))
                .collect();
            Some(RowTarget {
                words: target_words(scope.as_ref(), outputs),
                detail: outputs_detail(&ids, outputs),
            })
        })
    });
    let recedes = Memo::new(move |_| {
        targets.get().is_some_and(|host| {
            host.emphasis
                .with(|selected| layer.with(|layer| stands_back(layer, selected)))
        })
    });
    let answers_pointer = Memo::new(move |_| {
        targets.get().is_some_and(|host| {
            host.pointer
                .with(|pointer| layer.with(|layer| names_output(layer, pointer.as_deref())))
        })
    });
    // The canvas highlight this row raised must not outlive it.
    let lighting = StoredValue::new(false);
    let light = move |on: bool| {
        let Some(host) = targets.get_untracked() else {
            return;
        };
        let outputs = if on {
            host.outputs.with_untracked(|outputs| {
                let members: HashSet<&str> =
                    outputs.iter().map(|output| output.id.as_str()).collect();
                hover_outputs(&layer.get_untracked(), &members)
            })
        } else {
            HashSet::new()
        };
        if on || lighting.get_value() {
            lighting.set_value(on && !outputs.is_empty());
            host.hover.run(outputs);
        }
    };
    on_cleanup(move || {
        if lighting.try_get_value() == Some(true)
            && let Some(host) = targets.try_get_untracked().flatten()
        {
            let _ = host.hover.try_run(HashSet::new());
        }
    });
    // A host with nowhere to choose outputs gets the same words as plain
    // text, and so does a locked layer: a chip that opens nothing is worse
    // than none.
    let fixed_target = targets.with_untracked(|host| host.as_ref().is_some_and(|host| host.fixed));
    let edit_target = move |ev: web_sys::MouseEvent| {
        ev.stop_propagation();
        if let (Some(host), Some(element)) = (targets.get_untracked(), listener_element(&ev)) {
            host.edit.run((
                TargetSubject::Layer {
                    id: layer.get_untracked().id,
                    name: title.get_untracked(),
                },
                element,
            ));
        }
    };
    let is_effect = matches!(initial.source, LayerSource::Effect { .. });
    let is_media = matches!(initial.source, LayerSource::Media { .. });
    let place = Memo::new(move |_| {
        let id = layer.with(|layer| layer.id);
        group.with(|group| (group.iter().position(|member| *member == id), group.len()))
    });
    let show_reorder = move || place.get().1 > 1;
    let can_move_up = move || matches!(place.get(), (Some(at), count) if at + 1 < count);
    let can_move_down = move || matches!(place.get(), (Some(at), _) if at > 0);

    // How the layer blends. The bottom of a screen's stack reads in a
    // face's words; a stored zone holds its blend and amount itself.
    let meets_backdrop = Memo::new(move |_| backdrop.with(Option::is_some));
    let held_by_display = Memo::new(move |_| {
        backdrop.with(|held| held.as_ref().and_then(|held| held.display.clone()))
    });
    let blend_mode = Memo::new(move |_| {
        held_by_display
            .get()
            .map_or_else(|| layer.with(|layer| layer.blend), |held| held.blend)
    });
    let amount = Memo::new(move |_| {
        held_by_display
            .get()
            .map_or_else(|| layer.with(|layer| layer.opacity), |held| held.opacity)
            .clamp(0.0, 1.0)
    });
    let composition_zone = zone_id.clone();
    let set_composition = Callback::new(move |(mode, opacity): (BlendMode, f32)| {
        if writes.refuses(&composition_zone) {
            return;
        }
        // A stack that replaces what is behind it has no amount to blend by.
        let opacity = if meets_backdrop.get_untracked() && !mode.blends_with_base() {
            1.0
        } else {
            opacity.clamp(0.0, 1.0)
        };
        if let Some(held) = held_by_display.get_untracked() {
            leptos::task::spawn_local(async move {
                let result = api::update_display_face_composition(
                    &held.device_id,
                    Some(mode),
                    Some(opacity),
                )
                .await;
                if let Err(error) = result {
                    toasts::toast_error(&format!("Couldn't change how the face blends: {error}"));
                }
                let _ = on_layers_mutated.try_run(());
            });
            return;
        }
        let mut next = layer.get_untracked();
        next.blend = mode;
        next.opacity = opacity;
        update_layer(
            composition_zone.clone(),
            next,
            fence.get_untracked(),
            writes,
        );
    });

    let dormant_zone_id = zone_id.clone();

    // The source's own controls: an effect's parameters, a clip's playback.
    let controls_zone = zone_id.clone();
    // An LED layer's own controls sit under a rule, beneath its blend.
    let controls_class = if on_screen {
        ""
    } else {
        "border-t border-edge-subtle/40 pt-3"
    };
    let source_controls = move || {
        let zone_id = controls_zone.clone();
        view! {
                {is_effect
                    .then(|| {
                        view! {
                            <div class=controls_class>
                                <EffectControlsSection
                                    zone_id=zone_id.clone()
                                    layer=layer
                                    effect_cache=effect_cache
                                    on_layers_mutated=on_layers_mutated
                                    terms=terms
                                    face=is_face
                                />
                            </div>
                        }
                    })}
                {is_media
                    .then(|| {
                        view! {
                            <div class=controls_class>
                                {
                                    let zone_id = zone_id.clone();
                                    view! {
                                        <LockedEdits terms=terms>
                                            <MediaPlaybackSection
                                                zone_id=zone_id.clone()
                                                layer=layer
                                                fence=fence
                                                writes=writes
                                            />
                                        </LockedEdits>
                                    }
                                }
                            </div>
                        }
                    })}
        }
    };

    // How it blends, in a few words.
    let blend_summary = move || {
        let mode = blend_mode.get();
        let name = if meets_backdrop.get() {
            face_blend_option(mode).label.to_owned()
        } else {
            blend_options()
                .into_iter()
                .find(|(value, _)| value == blend_value(mode))
                .map(|(_, label)| label)
                .unwrap_or_default()
        };
        if mode.blends_with_base() || !meets_backdrop.get() {
            format!("{name} \u{b7} {:.0}%", amount.get() * 100.0)
        } else {
            name
        }
    };

    // How the layer blends: its mode, its amount, and for the bottom of a
    // screen's stack the one-tap looks.
    let blend_controls = move || {
        view! {
                // ── Blend ─────────────────────────────────────────────
                <div class="min-w-0 space-y-1.5">
                    <SilkSelect
                        aria_label=Signal::derive(move || {
                            if meets_backdrop.get() {
                                "Blend with what is behind".to_owned()
                            } else {
                                "Blend mode".to_owned()
                            }
                        })
                        value=Signal::derive(move || {
                            let mode = blend_mode.get();
                            if meets_backdrop.get() {
                                face_blend_value(mode).to_owned()
                            } else {
                                blend_value(mode).to_owned()
                            }
                        })
                        options=Signal::derive(move || {
                            if meets_backdrop.get() {
                                face_blend_select_options()
                            } else {
                                blend_options()
                            }
                        })
                        on_change=Callback::new(move |value: String| {
                            let mode = if meets_backdrop.get_untracked() {
                                parse_face_blend(&value)
                            } else {
                                parse_blend(&value)
                            };
                            set_composition.run((mode, amount.get_untracked()));
                        })
                        placeholder="Blend"
                        class="w-full border border-edge-subtle bg-surface-overlay/45 px-2.5 py-1.5 text-xs text-fg-primary"
                        label_class="font-medium"
                    />
                    <Show when=move || meets_backdrop.get()>
                        <p class="px-1 text-caption leading-relaxed text-fg-tertiary">
                            {move || face_blend_option(blend_mode.get()).blurb}
                        </p>
                    </Show>
                </div>

                // ── Opacity: the same slider as an effect's own controls ──
                <Show when=move || !meets_backdrop.get() || blend_mode.get().blends_with_base()>
                    <ValueSlider
                        label=Signal::derive(move || {
                            if meets_backdrop.get() { "Amount" } else { "Opacity" }.to_owned()
                        })
                        value=amount
                        range=ValueRange { min: 0.0, max: 1.0, step: 0.01 }
                        format=ValueFormat::percent()
                        default=Some(1.0)
                        on_commit=Some(Callback::new(move |value: f32| {
                            set_composition.run((blend_mode.get_untracked(), value));
                        }))
                        label_class=SLIDER_LABEL
                    />
                </Show>

                // One-tap looks for how a face sits on what is behind it.
                <Show when=move || meets_backdrop.get()>
                    <div class="flex flex-wrap gap-1.5" role="group" aria-label="Looks">
                        {FACE_BLEND_PRESETS
                            .iter()
                            .copied()
                            .map(|preset| {
                                let is_active = move || {
                                    blend_mode.get() == preset.mode
                                        && (amount.get() - preset.opacity).abs() <= 0.01
                                };
                                view! {
                                    <button
                                        type="button"
                                        class="rounded-md border px-2 py-1 text-caption font-medium transition-colors btn-press"
                                        class=("border-accent-muted", is_active)
                                        class=("bg-accent/10", is_active)
                                        class=("text-fg-primary", is_active)
                                        class=("border-edge-subtle/70", move || !is_active())
                                        class=("text-fg-tertiary", move || !is_active())
                                        class=("hover:text-fg-secondary", move || !is_active())
                                        aria-pressed=move || is_active().to_string()
                                        on:click=move |_| set_composition.run((preset.mode, preset.opacity))
                                    >
                                        {preset.label}
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>
                </Show>
        }
    };

    // Whether anything the disclosure shows is away from its default.
    let shaped = Memo::new(move |_| layer.with(|layer| *layer != unshaped(layer.clone())));
    let reset_zone = StoredValue::new(zone_id.clone());

    let chip_style = format!("background: rgba({accent_rgb}, 0.14)");
    let icon_style = format!("color: rgb({accent_rgb})");

    view! {
        <article
            class="overflow-hidden rounded-lg border border-edge-subtle/70 bg-surface-sunken/50 transition-[border-color,opacity] duration-150 hover:border-edge-subtle"
            class=("opacity-50", move || recedes.get())
            class=("hover:opacity-100", move || recedes.get())
            style:border-color=move || {
                answers_pointer
                    .get()
                    .then_some("color-mix(in oklch, var(--color-accent) 60%, transparent)")
            }
            data-layer-row=move || layer.with(|layer| layer.id.to_string())
            data-layer-recedes=move || recedes.get().to_string()
        >
            // ── Header: identity + ordering + delete ──────────────────
            // A grid, so the line under the name runs the card's full width
            // beneath the ordering buttons: a target's words need the room
            // more than the buttons need the height.
            <div
                class="grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-2.5 px-3 py-2.5"
                on:mouseenter=move |_| light(true)
                on:mouseleave=move |_| light(false)
            >
                <span
                    class="row-span-2 flex h-8 w-8 shrink-0 items-center justify-center rounded-lg"
                    style=chip_style
                >
                    <Icon icon=icon width="15px" height="15px" style=icon_style />
                </span>
                    <div class="flex min-w-0 items-center gap-1.5">
                        // A row the selection does not reach keeps its place
                        // and is marked, so the stack still reads in order.
                        <Show when=move || recedes.get()>
                            <span
                                class="h-1 w-1 shrink-0 rounded-full bg-fg-tertiary"
                                title="Does not apply to the selected output"
                            />
                        </Show>
                        {move || if folds.get() {
                            view! {
                                <button
                                    type="button"
                                    class="-my-1 flex min-h-7 min-w-0 items-center gap-1 rounded-md text-left text-sm font-semibold text-fg-primary transition-colors hover:text-accent pointer-coarse:min-h-11"
                                    aria-expanded=move || unfolded.get().to_string()
                                    title=move || if unfolded.get() { "Fold this layer" } else { "Open this layer's settings" }
                                    data-layer-fold=""
                                    on:click=move |_| toggle_row()
                                >
                                    <span class="min-w-0 truncate">{move || title.get()}</span>
                                    <span
                                        class="flex shrink-0 text-fg-tertiary transition-transform duration-150"
                                        class=("rotate-90", move || unfolded.get())
                                    >
                                        <Icon icon=LuChevronRight width="13px" height="13px" />
                                    </span>
                                </button>
                            }
                            .into_any()
                        } else {
                            view! {
                                <span class="min-w-0 truncate text-sm font-semibold text-fg-primary">
                                    {move || title.get()}
                                </span>
                            }
                            .into_any()
                        }}
                        {move || health_pill(health.get())}
                    </div>
                    <div class="col-span-2 col-start-2 row-start-2 flex min-w-0 items-center gap-1.5">
                        <span class="shrink-0 text-caption text-fg-tertiary">
                            {kind_word}
                        </span>
                        {move || {
                            let RowTarget { words, detail } = target.get()?;
                            if fixed_target || locked() {
                                return match words {
                                    TargetWords::WholeZone => None,
                                    TargetWords::Outputs { label, .. } => Some(view! {
                                        <span
                                            class="inline-flex min-w-0 max-w-[13rem] items-center gap-1 rounded-full border border-edge-subtle bg-surface-overlay px-1.5 py-0.5 text-caption font-medium text-fg-secondary"
                                            title=format!("Applies to {detail}")
                                            data-layer-target="fixed"
                                        >
                                            <span class="flex shrink-0 text-accent">
                                                <Icon icon=LuScan width="10px" height="10px" />
                                            </span>
                                            <span class="min-w-0 truncate">{label}</span>
                                        </span>
                                    }
                                    .into_any()),
                                    TargetWords::Dormant => Some(view! {
                                        <span
                                            class="inline-flex min-w-0 items-center gap-1 rounded-full border border-status-warning/30 bg-status-warning/10 px-1.5 py-0.5 text-caption font-medium text-status-warning"
                                            title="Its outputs have left this zone, so it draws nothing."
                                            data-layer-target="dormant"
                                        >
                                            <span class="flex shrink-0">
                                                <Icon icon=LuTriangleAlert width="10px" height="10px" />
                                            </span>
                                            <span class="min-w-0 truncate">{words.label().to_owned()}</span>
                                        </span>
                                    }
                                    .into_any()),
                                };
                            }
                            Some(match words {
                                TargetWords::WholeZone => view! {
                                    <button
                                        type="button"
                                        class="min-h-6 min-w-0 truncate rounded px-1 text-caption text-fg-tertiary transition-colors hover:bg-surface-hover/40 hover:text-fg-secondary"
                                        aria-haspopup="dialog"
                                        aria-label=move || format!("{} applies to the whole zone", title.get())
                                        title="Choose what this layer applies to"
                                        on:click=edit_target
                                    >
                                        {words.label().to_owned()}
                                    </button>
                                }
                                .into_any(),
                                TargetWords::Outputs { ref label, missing } => {
                                    let label = label.clone();
                                    let tip = if missing == 0 {
                                        format!("Applies to {detail}")
                                    } else {
                                        format!(
                                            "Applies to {detail}. {missing} more {} not in this zone.",
                                            if missing == 1 { "output is" } else { "outputs are" },
                                        )
                                    };
                                    let named = label.clone();
                                    view! {
                                        <button
                                            type="button"
                                            class=TARGET_CHIP
                                            aria-haspopup="dialog"
                                            aria-label=move || format!("{} applies to {named}", title.get())
                                            title=tip
                                            data-layer-target=""
                                            on:click=edit_target
                                        >
                                            <span class="flex shrink-0 text-accent">
                                                <Icon icon=LuScan width="10px" height="10px" />
                                            </span>
                                            <span class="min-w-0 truncate">{label}</span>
                                            {(missing > 0).then(|| view! {
                                                <span class="flex shrink-0 text-status-warning">
                                                    <Icon icon=LuTriangleAlert width="10px" height="10px" />
                                                </span>
                                            })}
                                            <span class="flex shrink-0 text-fg-tertiary transition-colors group-hover/target:text-fg-secondary">
                                                <Icon icon=LuChevronDown width="10px" height="10px" />
                                            </span>
                                        </button>
                                    }
                                    .into_any()
                                }
                                TargetWords::Dormant => {
                                    let zone_id = dormant_zone_id.clone();
                                    view! {
                                        <button
                                            type="button"
                                            class="inline-flex min-h-6 min-w-0 items-center gap-1 rounded-full border border-status-warning/30 bg-status-warning/10 px-1.5 text-caption font-medium text-status-warning transition-colors hover:border-status-warning/60"
                                            aria-haspopup="dialog"
                                            aria-label=move || format!("{} applies to outputs that are not in this zone", title.get())
                                            title="Its outputs have left this zone, so it draws nothing. Choose other outputs, or remove it."
                                            data-layer-target="dormant"
                                            on:click=edit_target
                                        >
                                            <span class="flex shrink-0">
                                                <Icon icon=LuTriangleAlert width="10px" height="10px" />
                                            </span>
                                            <span class="min-w-0 truncate">{words.label().to_owned()}</span>
                                        </button>
                                        <button
                                            type="button"
                                            class="min-h-6 shrink-0 rounded px-1 text-caption font-medium text-fg-tertiary transition-colors hover:bg-status-error/10 hover:text-status-error"
                                            aria-label=move || format!("Remove {}", title.get())
                                            on:click=move |_| delete_layer(
                                                zone_id.clone(),
                                                layer.get_untracked().id,
                                                title.get_untracked(),
                                                fence.get_untracked(),
                                                writes,
                                            )
                                        >
                                            "Remove"
                                        </button>
                                    }
                                    .into_any()
                                }
                            })
                        }}
                        <Show when=move || !shows_body.get()>
                            <span class="ml-auto shrink-0 pr-1 text-caption tabular-nums text-fg-tertiary">
                                {blend_summary}
                            </span>
                        </Show>
                    </div>
                <div class="col-start-3 row-start-1 flex shrink-0 items-center gap-1">
                    {on_copy.map(|on_copy| view! {
                        <button
                            type="button"
                            class="rounded-md p-1.5 text-fg-tertiary transition-colors hover:text-fg-primary btn-press"
                            title="Copy to every scene"
                            aria-label=move || format!("Copy {} to every scene", title.get())
                            on:click=move |_| on_copy.run(title.get_untracked())
                        >
                            <Icon icon=LuCopy width="14px" height="14px" />
                        </button>
                    })}
                    {let zone_id = zone_id.clone(); move || show_reorder()
                        .then(|| {
                            let zone_up = zone_id.clone();
                            let zone_down = zone_id.clone();
                            view! {
                                <button
                                    type="button"
                                    class="rounded-md p-1.5 text-fg-tertiary transition-colors hover:text-fg-primary disabled:opacity-25"
                                    disabled=move || !can_move_up() || locked()
                                    aria-label="Move layer up"
                                    title=move || refusal.get().unwrap_or_else(|| "Move layer up".to_owned())
                                    on:click=move |_| reorder_layer(
                                        zone_up.clone(),
                                        group.get_untracked(),
                                        layer.get_untracked().id,
                                        1,
                                        title.get_untracked(),
                                        fence.get_untracked(),
                                        writes,
                                    )
                                >
                                    <Icon icon=LuChevronUp width="14px" height="14px" />
                                </button>
                                <button
                                    type="button"
                                    class="rounded-md p-1.5 text-fg-tertiary transition-colors hover:text-fg-primary disabled:opacity-25"
                                    disabled=move || !can_move_down() || locked()
                                    aria-label="Move layer down"
                                    title=move || refusal.get().unwrap_or_else(|| "Move layer down".to_owned())
                                    on:click=move |_| reorder_layer(
                                        zone_down.clone(),
                                        group.get_untracked(),
                                        layer.get_untracked().id,
                                        -1,
                                        title.get_untracked(),
                                        fence.get_untracked(),
                                        writes,
                                    )
                                >
                                    <Icon icon=LuChevronDown width="14px" height="14px" />
                                </button>
                            }
                        })}
                    <button
                        type="button"
                        class="rounded-md p-1.5 text-fg-tertiary transition-colors hover:text-status-error btn-press disabled:cursor-not-allowed disabled:opacity-25 disabled:hover:text-fg-tertiary"
                        disabled=locked
                        aria-label=remove_words
                        title=move || refusal.get().unwrap_or_else(remove_words)
                        data-layer-remove=""
                        on:click={
                            let zone_id = zone_id.clone();
                            move |_| {
                                if on_remove.is_some_and(|ask| ask.run(title.get_untracked())) {
                                    return;
                                }
                                delete_layer(
                                    zone_id.clone(),
                                    layer.get_untracked().id,
                                    title.get_untracked(),
                                    fence.get_untracked(),
                                    writes,
                                );
                            }
                        }
                    >
                        <Icon icon=LuTrash2 width="14px" height="14px" />
                    </button>
                </div>
            </div>

            {move || shows_body.get().then(|| {
            let zone_id = reset_zone.get_value();
            view! {
            <div class="space-y-3 border-t border-edge-subtle/45 px-3 py-3">
                // A layer on a screen leads with what it is: a face's own
                // settings come before how it blends.
                {on_screen.then(&source_controls)}
                // While nothing can write how this stack meets what is
                // behind it, no control pretends to.
                <div class:hidden=move || backdrop.with(|backdrop| backdrop.as_ref().is_some_and(|backdrop| backdrop.fixed))>
                {if on_screen {
                    // A face's settings are what the panel is for. How the
                    // stack blends waits under them, closed until asked for.
                    view! {
                        <details
                            class="group/disclosure rounded-lg border border-edge-subtle/55 bg-surface-overlay/25"
                            open=blend_shown.get_value()
                            data-blend-disclosure=""
                        >
                            <summary
                                class="flex cursor-pointer items-center gap-1.5 px-3 py-2 text-caption font-semibold text-fg-secondary"
                                on:click=move |event| {
                                    let open = press_opens(&event);
                                    blend_shown.set_value(open);
                                    if let Some(report) = on_blend_disclosure {
                                        report.run(open);
                                    }
                                }
                            >
                                <span class=DISCLOSURE_CHEVRON>
                                    <Icon icon=LuChevronRight width="12px" height="12px" />
                                </span>
                                <span class="shrink-0">
                                    {move || if meets_backdrop.get() { "Blend with what is behind" } else { "Blend" }}
                                </span>
                                <span class="ml-auto min-w-0 truncate pl-2 font-normal text-fg-tertiary">
                                    {blend_summary}
                                </span>
                            </summary>
                            <div class="border-t border-edge-subtle/45 px-3 py-3">
                                <LockedEdits terms=terms>
                                    <div class="space-y-3">{blend_controls()}</div>
                                </LockedEdits>
                            </div>
                        </details>
                    }
                    .into_any()
                } else {
                    view! {
                        <LockedEdits terms=terms>
                            <div class="space-y-3">{blend_controls()}</div>
                        </LockedEdits>
                    }
                    .into_any()
                }}
                </div>
                {(!on_screen).then(&source_controls)}

                // ── Transform & color disclosure ──────────────────────
                <details
                    class="group/disclosure rounded-lg border border-edge-subtle/55 bg-surface-overlay/25"
                    open=shape_shown.get_value()
                >
                    <summary
                        class="flex cursor-pointer items-center gap-1.5 px-3 py-2 text-caption font-semibold text-fg-secondary"
                        on:click=move |event| {
                            let open = press_opens(&event);
                            shape_shown.set_value(open);
                            on_disclosure.run(open);
                        }
                    >
                        <span class=DISCLOSURE_CHEVRON>
                            <Icon icon=LuChevronRight width="12px" height="12px" />
                        </span>
                        "Transform & Color"
                        <Show when=move || shaped.get()>
                            // Keep the button padding inside the summary's existing
                            // space so the first edit doesn't shift the sliders.
                            <button
                                type="button"
                                class="ml-auto -my-0.5 rounded px-1.5 py-0.5 text-caption font-medium text-fg-tertiary transition-colors hover:bg-surface-hover/40 hover:text-fg-primary btn-press disabled:cursor-not-allowed disabled:opacity-40"
                                disabled=locked
                                title=move || refusal.get().unwrap_or_else(|| {
                                    "Reset fit, brightness, saturation, tint and scale".to_owned()
                                })
                                data-layer-reset=""
                                on:click=move |event| {
                                    // The button sits in the summary and
                                    // must not fold the disclosure.
                                    event.prevent_default();
                                    event.stop_propagation();
                                    update_layer(
                                        reset_zone.get_value(),
                                        unshaped(layer.get_untracked()),
                                        fence.get_untracked(),
                                        writes,
                                    );
                                }
                            >
                                "Reset"
                            </button>
                        </Show>
                    </summary>
                    <div class="border-t border-edge-subtle/45 px-3 py-3">
                        <LockedEdits terms=terms>
                            <div class="space-y-3">
                                <SilkSelect
                                    aria_label="Fit"
                                    value=Signal::derive(move || fit_value(layer.get().transform.fit).to_owned())
                                    options=Signal::derive(fit_options)
                                    on_change=Callback::new({
                                        let zone_id = zone_id.clone();
                                        move |value: String| {
                                            let mut next = layer.get_untracked();
                                            next.transform.fit = parse_fit(&value);
                                            update_layer(
                                                zone_id.clone(),
                                                next,
                                                fence.get_untracked(),
                                                writes,
                                            );
                                        }
                                    })
                                    placeholder="Fit"
                                    class="border border-edge-subtle bg-surface-sunken/55 px-2.5 py-1.5 text-caption text-fg-primary"
                                    label_class="font-mono"
                                />
                                <div class="space-y-0.5">
                                    <LayerSlider
                                        label="Brightness"
                                        value=Signal::derive(move || layer.get().adjust.brightness)
                                        min=0.0
                                        max=4.0
                                        step=0.05
                                        default=LayerAdjust::default().brightness
                                        on_change=Callback::new({
                                            let zone_id = zone_id.clone();
                                            move |value: f32| {
                                                let mut next = layer.get_untracked();
                                                next.adjust.brightness = value.clamp(0.0, 4.0);
                                                update_layer(
                                                    zone_id.clone(),
                                                    next,
                                                    fence.get_untracked(),
                                                    writes,
                                                );
                                            }
                                        })
                                    />
                                    <LayerSlider
                                        label="Saturation"
                                        value=Signal::derive(move || layer.get().adjust.saturation)
                                        min=0.0
                                        max=4.0
                                        step=0.05
                                        default=LayerAdjust::default().saturation
                                        on_change=Callback::new({
                                            let zone_id = zone_id.clone();
                                            move |value: f32| {
                                                let mut next = layer.get_untracked();
                                                next.adjust.saturation = value.clamp(0.0, 4.0);
                                                update_layer(
                                                    zone_id.clone(),
                                                    next,
                                                    fence.get_untracked(),
                                                    writes,
                                                );
                                            }
                                        })
                                    />
                                    <LayerSlider
                                        label="Tint"
                                        value=Signal::derive(move || layer.get().adjust.tint_strength)
                                        min=0.0
                                        max=1.0
                                        step=0.01
                                        default=LayerAdjust::default().tint_strength
                                        on_change=Callback::new({
                                            let zone_id = zone_id.clone();
                                            move |value: f32| {
                                                let mut next = layer.get_untracked();
                                                next.adjust.tint_strength = value.clamp(0.0, 1.0);
                                                update_layer(
                                                    zone_id.clone(),
                                                    next,
                                                    fence.get_untracked(),
                                                    writes,
                                                );
                                            }
                                        })
                                    />
                                    <LayerSlider
                                        label="Scale X"
                                        value=Signal::derive(move || layer.get().transform.scale[0])
                                        min=0.1
                                        max=4.0
                                        step=0.05
                                        default=LayerTransform::default().scale[0]
                                        on_change=Callback::new({
                                            let zone_id = zone_id.clone();
                                            move |value: f32| {
                                                let mut next = layer.get_untracked();
                                                next.transform.scale[0] = value.clamp(0.1, 4.0);
                                                update_layer(
                                                    zone_id.clone(),
                                                    next,
                                                    fence.get_untracked(),
                                                    writes,
                                                );
                                            }
                                        })
                                    />
                                    <LayerSlider
                                        label="Scale Y"
                                        value=Signal::derive(move || layer.get().transform.scale[1])
                                        min=0.1
                                        max=4.0
                                        step=0.05
                                        default=LayerTransform::default().scale[1]
                                        on_change=Callback::new({
                                            let zone_id = zone_id.clone();
                                            move |value: f32| {
                                                let mut next = layer.get_untracked();
                                                next.transform.scale[1] = value.clamp(0.1, 4.0);
                                                update_layer(
                                                    zone_id.clone(),
                                                    next,
                                                    fence.get_untracked(),
                                                    writes,
                                                );
                                            }
                                        })
                                    />
                                </div>
                            </div>
                        </LockedEdits>
                    </div>
                </details>
            </div>
            }})}
        </article>
    }
}

/// One of a layer's own values, written when the slider comes to rest: a
/// layer write replaces the layer, which is too heavy to follow a drag.
#[component]
fn LayerSlider(
    label: &'static str,
    value: Signal<f32>,
    min: f32,
    max: f32,
    step: f32,
    default: f32,
    on_change: Callback<f32>,
) -> impl IntoView {
    view! {
        <ValueSlider
            label=label
            value=value
            range=ValueRange { min, max, step }
            format=ValueFormat::plain(2)
            default=Some(default)
            on_commit=Some(on_change)
            label_class=SLIDER_LABEL
        />
    }
}

/// A small status pill for a layer's runtime health. A healthy (`Active`)
/// or not-yet-reported layer shows nothing — the pill flags only trouble.
fn health_pill(health: Option<LayerHealth>) -> impl IntoView {
    health.and_then(|health| {
        let (label, classes, tooltip): (&str, &str, String) = match health {
            LayerHealth::Active => return None,
            LayerHealth::Loading => (
                "Loading",
                "border-status-info/30 bg-status-info/10 text-status-info",
                "Layer is still loading".to_owned(),
            ),
            LayerHealth::Stalled => (
                "Stalled",
                "border-status-warning/30 bg-status-warning/10 text-status-warning",
                "Layer producer has stalled".to_owned(),
            ),
            LayerHealth::AssetMissing => (
                "Missing",
                "border-status-error/30 bg-status-error/10 text-status-error",
                "Layer asset is missing".to_owned(),
            ),
            LayerHealth::Failed { reason } => (
                "Failed",
                "border-status-error/30 bg-status-error/10 text-status-error",
                format!("Layer failed: {reason}"),
            ),
        };
        Some(view! {
            <span
                class=format!(
                    "shrink-0 rounded-full border px-1.5 py-0.5 text-micro font-semibold \
                     uppercase tracking-wide {classes}",
                )
                title=tooltip
            >
                {label}
            </span>
        })
    })
}
