use leptos::prelude::*;

use crate::components::canvas_preview::CanvasPreview;
use crate::display_rotation::MountedPreview;
use crate::media::{MediaUse, use_media_source};
use crate::ws::{CanvasFrame, CanvasPixelFormat};
use hypercolor_leptos_ext::canvas::{
    blob_url_from_bytes, revoke_blob_url, supports_bitmap_worker_canvas,
};

fn supports_display_preview_canvas() -> bool {
    supports_bitmap_worker_canvas()
}

fn jpeg_frame_blob_url(frame: &CanvasFrame) -> Option<String> {
    if frame.pixel_format() != CanvasPixelFormat::Jpeg {
        return None;
    }

    blob_url_from_bytes(frame.pixels_js(), "image/jpeg").ok()
}

/// Empty state shown while the display has not produced a preview frame
/// yet. A `quiet` host is too small for words and shows the bare panel. Every
/// host is black in both themes, so the words are light in both.
fn preview_pending_state(quiet: bool) -> impl IntoView {
    if quiet {
        return view! { <div class="h-full w-full bg-black/40" /> }.into_any();
    }
    view! {
        <div class="flex h-full w-full flex-col items-center justify-center gap-1.5 bg-black/40 text-center">
            <span class="text-caption font-medium tracking-wide text-white/80">
                "No preview yet"
            </span>
            <span class="px-4 text-caption leading-relaxed text-white/70">
                "Assign a face to start rendering"
            </span>
        </div>
    }
    .into_any()
}

#[component]
pub fn DisplayPreviewSurface(
    #[prop(into)] frame: Signal<Option<CanvasFrame>>,
    /// Daemon route of the display's latest composited still.
    fallback_route: String,
    aspect_ratio: String,
    /// How the panel is mounted, for hosts that show the frame the way
    /// its viewer sees it. Without it the frame shows as sent.
    #[prop(optional)]
    mounted: Option<MountedPreview>,
    #[prop(into)] aria_label: String,
    #[prop(into)] container_class: String,
    /// Show no words while there is no picture: for a host the size of a
    /// thumbnail.
    #[prop(optional)]
    quiet: bool,
) -> impl IntoView {
    let (host_style, frame_style) = mounted.map_or_else(
        || (format!("aspect-ratio: {aspect_ratio};"), String::new()),
        |mounted| (mounted.host_style, mounted.frame_style),
    );
    let prefer_canvas_presenter = supports_display_preview_canvas();
    let canvas_aspect_ratio = aspect_ratio.clone();
    let fallback_alt = aria_label.clone();
    let canvas_aria_label = aria_label.clone();
    let fallback_alt_for_canvas = fallback_alt.clone();
    let fallback = use_media_source(Signal::stored(Some(fallback_route)), MediaUse::LiveStill);
    let (live_blob_url, set_live_blob_url) = signal(None::<String>);
    // The demand-driven preview endpoint 404s until the display produces a
    // frame; a failed load swaps to a designed empty state instead of the
    // browser's broken-image glyph.
    let (fallback_failed, set_fallback_failed) = signal(false);
    let fallback_missing =
        Signal::derive(move || fallback_failed.get() || fallback.get().is_unavailable());

    Effect::new(move |previous: Option<Option<String>>| {
        if let Some(Some(old_url)) = previous.as_ref() {
            revoke_blob_url(old_url);
        }

        if prefer_canvas_presenter {
            set_live_blob_url.set(None);
            return None;
        }

        let next_url = frame.get().as_ref().and_then(jpeg_frame_blob_url);
        set_live_blob_url.set(next_url.clone());
        next_url
    });
    on_cleanup(move || {
        if let Some(url) = live_blob_url.get_untracked() {
            revoke_blob_url(&url);
        }
    });
    // Only a picture turns with the mount. The empty state is words, and
    // they read upright however the panel hangs.
    let shows_picture = Memo::new(move |_| {
        let live = if prefer_canvas_presenter {
            frame.with(Option::is_some)
        } else {
            live_blob_url.with(Option::is_some)
        };
        live || !fallback_missing.get()
    });

    view! {
        <div class=container_class style=host_style>
            <div
                class="h-full w-full"
                style=move || shows_picture.get().then(|| frame_style.clone())
            >
            {move || {
                if prefer_canvas_presenter {
                    let fallback_alt = fallback_alt_for_canvas.clone();
                    let canvas_aspect_ratio = canvas_aspect_ratio.clone();
                    let canvas_aria_label = canvas_aria_label.clone();
                    return view! {
                        <Show
                            when=move || frame.get().is_some()
                            fallback=move || {
                                let fallback_alt = fallback_alt.clone();
                                view! {
                                    <Show
                                        when=move || !fallback_missing.get()
                                        fallback=move || preview_pending_state(quiet)
                                    >
                                        <img
                                            class="h-full w-full object-cover"
                                            src=move || fallback.get().url()
                                            alt=fallback_alt.clone()
                                            loading="eager"
                                            decoding="async"
                                            draggable="false"
                                            on:error=move |_| set_fallback_failed.set(true)
                                            on:load=move |_| set_fallback_failed.set(false)
                                        />
                                    </Show>
                                }
                            }
                        >
                            <CanvasPreview
                                frame=frame
                                fps=Signal::derive(|| 0.0_f32)
                                show_fps=false
                                fps_target=Signal::derive(|| 0_u32)
                                max_width="100%".to_string()
                                image_rendering="auto".to_string()
                                coordinate_aspect=canvas_aspect_ratio.clone()
                                aria_label=canvas_aria_label.clone()
                                register_main_preview_consumer=false
                            />
                        </Show>
                    }
                    .into_any();
                }

                let live = live_blob_url.get();
                let has_live = live.is_some();
                let src = move || live.clone().or_else(|| fallback.get().url());
                let fallback_alt = fallback_alt.clone();
                view! {
                    <Show
                        when=move || has_live || !fallback_missing.get()
                        fallback=move || preview_pending_state(quiet)
                    >
                        <img
                            class="h-full w-full object-cover"
                            src=src.clone()
                            alt=fallback_alt.clone()
                            loading="eager"
                            decoding="async"
                            draggable="false"
                            on:error=move |_| set_fallback_failed.set(true)
                            on:load=move |_| set_fallback_failed.set(false)
                        />
                    </Show>
                }
                .into_any()
            }}
            </div>
        </div>
    }
}
