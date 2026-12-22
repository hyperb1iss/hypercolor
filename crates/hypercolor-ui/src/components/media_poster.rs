//! A still for video clips, which the daemon does not thumbnail.
//!
//! A grid cannot simply mount one `<video>` per clip. The daemon answers a
//! clip as one whole body, so every mounted element would hold a connection
//! open for as long as the page lives, and a browser allows only six to one
//! host: half a dozen clips would stall every other request. Clips are read
//! one at a time instead, each is let go as soon as one frame is drawn, and
//! the drawing is kept for the rest of the session.

use hypercolor_types::asset::AssetId;
use leptos::prelude::*;

use crate::components::media_preview::VideoMeta;

/// A frame from a clip, with what the browser learned while reading it.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipPoster {
    /// A `data:` URL.
    pub url: String,
    pub meta: VideoMeta,
}

/// The still for the clip `id`, `None` until it is drawn and for good when
/// the browser cannot play the clip. Under a Remote bridge it stays `None`:
/// there a clip arrives whole or not at all, which is far too much to fetch
/// for a picture of it.
pub fn use_clip_poster(id: AssetId, route: String) -> Signal<Option<ClipPoster>> {
    let poster = RwSignal::new(None::<ClipPoster>);
    #[cfg(target_arch = "wasm32")]
    if !crate::remote_bridge::is_available() {
        browser::request(id, route, poster);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (id, route);
    poster.into()
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, VecDeque};

    use hypercolor_leptos_ext::canvas::{context_2d, create_canvas, set_canvas_size};
    use hypercolor_types::asset::AssetId;
    use leptos::prelude::*;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::HtmlVideoElement;

    use super::ClipPoster;
    use crate::components::media_preview::VideoMeta;

    /// Wide enough for a card at twice its size.
    const POSTER_WIDTH: u32 = 480;
    const POSTER_QUALITY: f64 = 0.85;
    /// How long one clip may hold up the ones behind it.
    const PATIENCE_MS: i32 = 8_000;
    const SEEK_PATIENCE_MS: i32 = 1_500;
    /// Clips tend to open on black, so the still comes from a little way in.
    const POSTER_AT_SECS: f64 = 1.0;

    struct Request {
        id: AssetId,
        route: String,
        poster: RwSignal<Option<ClipPoster>>,
    }

    thread_local! {
        /// `None` marks a clip that could not be drawn, so it is not retried.
        static DRAWN: RefCell<HashMap<AssetId, Option<ClipPoster>>> =
            RefCell::new(HashMap::new());
        static WAITING: RefCell<VecDeque<Request>> = const { RefCell::new(VecDeque::new()) };
        static DRAWING: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn request(id: AssetId, route: String, poster: RwSignal<Option<ClipPoster>>) {
        if let Some(drawn) = DRAWN.with_borrow(|drawn| drawn.get(&id).cloned()) {
            poster.set(drawn);
            return;
        }
        WAITING.with_borrow_mut(|waiting| waiting.push_back(Request { id, route, poster }));
        if DRAWING.replace(true) {
            return;
        }
        leptos::task::spawn_local(async {
            while let Some(next) = WAITING.with_borrow_mut(VecDeque::pop_front) {
                // The card that asked may have gone while others were drawn.
                if next.poster.try_get_untracked().is_none() {
                    continue;
                }
                let cached = DRAWN.with_borrow(|drawn| drawn.get(&next.id).cloned());
                let drawn = match cached {
                    Some(drawn) => drawn,
                    None => {
                        let drawn = draw(&next.route).await;
                        DRAWN.with_borrow_mut(|cache| cache.insert(next.id, drawn.clone()));
                        drawn
                    }
                };
                let _ = next.poster.try_set(drawn);
            }
            DRAWING.set(false);
        });
    }

    async fn draw(route: &str) -> Option<ClipPoster> {
        let src = crate::api::client::daemon_url(route).filter(|url| !url.is_empty())?;
        let video = web_sys::window()?
            .document()?
            .create_element("video")
            .ok()?
            .dyn_into::<HtmlVideoElement>()
            .ok()?;
        video.set_muted(true);
        video.set_preload("auto");
        let loaded = settled(&video, "loadeddata", PATIENCE_MS);
        video.set_src(&src);
        loaded.await;
        let poster = frame(&video).await;
        // Dropping the source is what ends the download.
        let _ = video.remove_attribute("src");
        video.load();
        poster
    }

    async fn frame(video: &HtmlVideoElement) -> Option<ClipPoster> {
        let (width, height) = (video.video_width(), video.video_height());
        if width == 0 || height == 0 {
            return None;
        }
        let duration_secs = video.duration();
        if duration_secs.is_finite() && duration_secs > 0.0 {
            let sought = settled(video, "seeked", SEEK_PATIENCE_MS);
            video.set_current_time(POSTER_AT_SECS.min(duration_secs / 2.0));
            sought.await;
        }

        let canvas = create_canvas().ok()?;
        let drawn_width = width.min(POSTER_WIDTH);
        let drawn_height = (height * drawn_width / width).max(1);
        set_canvas_size(&canvas, drawn_width, drawn_height);
        context_2d(&canvas)?
            .draw_image_with_html_video_element_and_dw_and_dh(
                video,
                0.0,
                0.0,
                f64::from(drawn_width),
                f64::from(drawn_height),
            )
            .ok()?;
        let url = canvas
            .to_data_url_with_type_and_encoder_options(
                "image/webp",
                &JsValue::from_f64(POSTER_QUALITY),
            )
            .ok()?;
        Some(ClipPoster {
            url,
            meta: VideoMeta {
                duration_secs,
                width,
                height,
            },
        })
    }

    /// Resolves once `video` fires `event` or fails, or after `patience_ms`
    /// of neither. The caller reads the outcome from the element.
    fn settled(
        video: &HtmlVideoElement,
        event: &str,
        patience_ms: i32,
    ) -> impl Future<Output = ()> + use<> {
        let done = js_sys::Promise::new(&mut |resolve, _| {
            for name in [event, "error"] {
                let _ = video.add_event_listener_with_callback(name, &resolve);
            }
            if let Some(window) = web_sys::window() {
                let _ = window
                    .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, patience_ms);
            }
        });
        async move {
            let _ = JsFuture::from(done).await;
        }
    }
}
