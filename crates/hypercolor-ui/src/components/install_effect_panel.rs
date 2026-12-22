//! Adds an effect from a file: pick it, see what it is, install it.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use hypercolor_leptos_ext::events::Change;
use leptos::html;
use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_router::hooks::use_navigate;
use wasm_bindgen_futures::JsFuture;

use crate::api;
use crate::app::EffectsContext;
use crate::components::modal::Modal;
use crate::icons::*;
use crate::toasts;

#[derive(Clone)]
struct InstallPreview {
    author: Option<String>,
    controls: usize,
    description: Option<String>,
    errors: Vec<String>,
    file_name: String,
    presets: usize,
    title: String,
    warnings: Vec<String>,
}

/// The button that picks an effect file, and the dialog that shows what is
/// in it before anything is installed.
#[component]
pub fn InstallEffectPanel() -> impl IntoView {
    let fx = expect_context::<EffectsContext>();
    let navigate = use_navigate();
    let input_ref = NodeRef::<html::Input>::new();
    let (panel_open, set_panel_open) = signal(false);
    let (is_uploading, set_is_uploading) = signal(false);
    let (pending_file, set_pending_file) = signal(None::<web_sys::File>);
    let (preview, set_preview) = signal(None::<InstallPreview>);

    let open_picker = {
        Callback::new(move |_| {
            if let Some(input) = input_ref.get() {
                input.click();
            }
        })
    };

    let close_panel = Callback::new(move |_| {
        set_panel_open.set(false);
        set_is_uploading.set(false);
    });

    let on_change = move |ev: web_sys::Event| {
        let event = Change::from_event(ev);
        let Some(file) = event.files().and_then(|files| files.get(0)) else {
            return;
        };

        set_panel_open.set(true);
        set_preview.set(None);
        set_pending_file.set(None);

        let file_for_task = file.clone();
        leptos::task::spawn_local(async move {
            match read_file_text(&file_for_task).await {
                Ok(html) => {
                    set_pending_file.set(Some(file_for_task.clone()));
                    set_preview.set(Some(parse_install_preview(&file_for_task.name(), &html)));
                }
                Err(error) => {
                    log::warn!("failed to read selected effect file: {error}");
                    toasts::toast_error("Couldn't read that file.");
                    set_panel_open.set(false);
                }
            }
        });
    };

    let install_effect = {
        let navigate = navigate.clone();
        Callback::new(move |_| {
            if is_uploading.get_untracked() {
                return;
            }

            let Some(file) = pending_file.get_untracked() else {
                return;
            };

            set_is_uploading.set(true);
            let fx = fx;
            let navigate = navigate.clone();
            leptos::task::spawn_local(async move {
                match api::upload_effect(file).await {
                    Ok(installed) => {
                        fx.refresh_effects.run(());
                        toasts::toast_success(&format!("{} is ready to use", installed.name));
                        set_panel_open.set(false);
                        set_preview.set(None);
                        set_pending_file.set(None);
                        if let Some(input) = input_ref.get() {
                            input.set_value("");
                        }
                        navigate("/effects", Default::default());
                    }
                    Err(error) => {
                        toasts::toast_error(&format!("Couldn't install the effect: {error}"));
                    }
                }

                set_is_uploading.set(false);
            });
        })
    };

    let installable = Memo::new(move |_| {
        !is_uploading.get()
            && preview.with(|preview| {
                preview
                    .as_ref()
                    .is_some_and(|preview| preview.errors.is_empty())
            })
    });

    view! {
        <div class="shrink-0">
            <input
                type="file"
                accept=".html,text/html"
                class="hidden"
                node_ref=input_ref
                on:change=on_change
            />

            <button
                type="button"
                class="inline-flex h-9 items-center gap-2 rounded-lg border border-edge-subtle bg-surface-overlay px-3 \
                       text-xs font-medium text-fg-secondary transition-colors hover:border-edge-default \
                       hover:text-fg-primary glow-ring max-md:h-[44px] max-md:w-[44px] max-md:justify-center max-md:px-0"
                title="Add an effect from a file"
                aria-label="Install effect"
                on:click=move |_| open_picker.run(())
            >
                <Icon icon=LuDownload width="14px" height="14px" />
                <span class="max-md:hidden">"Install effect"</span>
            </button>

            <Show when=move || panel_open.get()>
                <Modal
                    on_close=close_panel
                    label="Install effect"
                    dismissible=Signal::derive(move || !is_uploading.get())
                    container_class="fixed inset-0 z-50 flex items-center justify-center p-4 outline-none"
                    backdrop_class="absolute inset-0 bg-black/60"
                >
                    <div class="relative flex max-h-full w-full max-w-[420px] flex-col overflow-hidden rounded-xl \
                                border border-edge-subtle bg-surface-overlay animate-enter-fade">
                        <div class="flex items-center justify-between gap-3 border-b border-edge-subtle py-3 pl-4 pr-3">
                            <h2 class="text-sm font-semibold text-fg-primary">"Install effect"</h2>
                            <button
                                type="button"
                                class="flex size-7 items-center justify-center rounded-lg text-fg-tertiary \
                                       transition-colors hover:bg-surface-hover hover:text-fg-primary \
                                       disabled:opacity-50 pointer-coarse:size-[44px]"
                                aria-label="Close"
                                disabled=move || is_uploading.get()
                                on:click=move |_| close_panel.run(())
                            >
                                <Icon icon=LuX width="15px" height="15px" />
                            </button>
                        </div>

                        <div class="min-h-0 flex-1 overflow-y-auto p-4">
                            {move || match preview.get() {
                                Some(preview) => view! { <InstallSummary preview=preview /> }.into_any(),
                                None => view! {
                                    <div class="flex items-center gap-2.5 text-xs text-fg-secondary">
                                        <span class="flex animate-spin">
                                            <Icon icon=LuLoader width="15px" height="15px" />
                                        </span>
                                        "Reading the file..."
                                    </div>
                                }
                                    .into_any(),
                            }}
                        </div>

                        <div class="flex items-center justify-between gap-3 border-t border-edge-subtle px-4 py-3">
                            <button
                                type="button"
                                class="h-8 rounded-lg border border-edge-subtle px-3 text-xs font-medium text-fg-secondary \
                                       transition-colors hover:border-edge-default hover:text-fg-primary \
                                       disabled:opacity-50 pointer-coarse:h-[44px]"
                                disabled=move || is_uploading.get()
                                on:click=move |_| open_picker.run(())
                            >
                                "Choose another file"
                            </button>
                            <button
                                type="button"
                                class="inline-flex h-8 items-center gap-2 rounded-lg border px-4 text-xs font-medium \
                                       transition-colors disabled:cursor-not-allowed pointer-coarse:h-[44px]"
                                class=("border-accent", installable)
                                class=("bg-accent", installable)
                                class=("text-white", installable)
                                class=("hover:bg-accent-hover", installable)
                                class=("border-edge-subtle", move || !installable.get())
                                class=("bg-surface-sunken", move || !installable.get())
                                class=("text-fg-tertiary", move || !installable.get())
                                disabled=move || !installable.get()
                                on:click=move |_| install_effect.run(())
                            >
                                {move || if is_uploading.get() { "Installing..." } else { "Install" }}
                            </button>
                        </div>
                    </div>
                </Modal>
            </Show>
        </div>
    }
}

/// What the chosen file holds, and whether it can be installed.
#[component]
fn InstallSummary(preview: InstallPreview) -> impl IntoView {
    let InstallPreview {
        author,
        controls,
        description,
        errors,
        file_name,
        presets,
        title,
        warnings,
    } = preview;
    let count = |count: usize, one: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{count} {one}s")),
    };
    let contents = [
        author.map(|author| format!("by {author}")),
        count(controls, "control"),
        count(presets, "preset"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let subtitle = if contents.is_empty() {
        file_name.clone()
    } else {
        contents
    };

    view! {
        <div class="space-y-3 text-xs leading-relaxed">
            <div>
                <div class="text-sm font-semibold text-fg-primary">{title}</div>
                <div class="truncate text-caption text-fg-tertiary" title=file_name>
                    {subtitle}
                </div>
            </div>

            {description.map(|description| view! { <p class="text-fg-secondary">{description}</p> })}

            {(!errors.is_empty()).then(|| view! {
                <div class="rounded-lg border border-status-error/40 px-3 py-2.5">
                    <div class="flex items-center gap-2 font-medium text-status-error">
                        <Icon icon=LuTriangleAlert width="14px" height="14px" />
                        "This file can't be installed yet"
                    </div>
                    <p class="mt-1 text-fg-secondary">"The effect's author needs to fix these:"</p>
                    <ul class="mt-1 list-disc space-y-0.5 pl-4 text-fg-secondary">
                        {errors.into_iter().map(|error| view! { <li>{error}</li> }).collect_view()}
                    </ul>
                </div>
            })}

            {(!warnings.is_empty()).then(|| view! {
                <details class="text-caption text-fg-tertiary">
                    <summary class="cursor-pointer py-1 hover:text-fg-secondary">"Notes for the effect's author"</summary>
                    <ul class="list-disc space-y-0.5 pl-4">
                        {warnings.into_iter().map(|warning| view! { <li>{warning}</li> }).collect_view()}
                    </ul>
                </details>
            })}
        </div>
    }
}

async fn read_file_text(file: &web_sys::File) -> Result<String, String> {
    let text = JsFuture::from(file.text())
        .await
        .map_err(|error| format!("{error:?}"))?;
    text.as_string()
        .ok_or_else(|| "selected file did not decode to text".to_owned())
}

fn parse_install_preview(file_name: &str, html: &str) -> InstallPreview {
    let sanitized = strip_html_comments(html);
    let title = extract_html_title(&sanitized).unwrap_or_else(|| file_stem(file_name));
    let mut author = None;
    let mut description = None;
    let mut version = None;
    let mut controls = 0usize;
    let mut presets = 0usize;
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut seen_controls = HashSet::new();

    for tag in extract_start_tags(&sanitized, "meta") {
        let attrs = parse_tag_attributes(&tag);

        if let Some(preset_name) = attr_value(&attrs, "preset") {
            presets += 1;
            let Some(raw_controls) = attr_value(&attrs, "preset-controls") else {
                errors.push(format!(
                    "Preset \"{}\" is missing preset-controls JSON.",
                    normalize_whitespace(preset_name)
                ));
                continue;
            };

            if serde_json::from_str::<serde_json::Value>(raw_controls)
                .ok()
                .and_then(|value| value.as_object().cloned())
                .is_none()
            {
                errors.push(format!(
                    "Preset \"{}\" has invalid preset-controls JSON.",
                    normalize_whitespace(preset_name)
                ));
            }
            continue;
        }

        if let Some(property) = attr_value(&attrs, "property") {
            controls += 1;
            if !seen_controls.insert(property.to_owned()) {
                errors.push(format!("Duplicate control property \"{property}\"."));
            }

            let control_type = attr_value(&attrs, "type")
                .unwrap_or("number")
                .trim()
                .to_ascii_lowercase();
            if !matches!(
                control_type.as_str(),
                "number"
                    | "boolean"
                    | "color"
                    | "combobox"
                    | "dropdown"
                    | "hue"
                    | "text"
                    | "textfield"
                    | "input"
                    | "sensor"
                    | "area"
                    | "rect"
            ) {
                errors.push(format!(
                    "Control \"{property}\" uses unknown type \"{control_type}\"."
                ));
            }

            if matches!(control_type.as_str(), "combobox" | "dropdown")
                && attr_value(&attrs, "values").is_none()
            {
                errors.push(format!(
                    "Control \"{property}\" is missing its combobox values."
                ));
            }

            let min = attr_value(&attrs, "min").and_then(|value| value.parse::<f32>().ok());
            let max = attr_value(&attrs, "max").and_then(|value| value.parse::<f32>().ok());
            if let (Some(min), Some(max)) = (min, max)
                && min >= max
            {
                errors.push(format!("Control \"{property}\" has min >= max."));
            }

            continue;
        }

        description =
            description.or_else(|| attr_value(&attrs, "description").map(ToOwned::to_owned));
        author = author.or_else(|| {
            attr_value(&attrs, "publisher")
                .map(ToOwned::to_owned)
                .or_else(|| {
                    (attr_value(&attrs, "name") == Some("author"))
                        .then(|| attr_value(&attrs, "content").map(ToOwned::to_owned))
                        .flatten()
                })
        });
        version = version.or_else(|| {
            (attr_value(&attrs, "name") == Some("hypercolor-version"))
                .then(|| attr_value(&attrs, "content").map(ToOwned::to_owned))
                .flatten()
                .or_else(|| attr_value(&attrs, "hypercolor-version").map(ToOwned::to_owned))
        });
    }

    if extract_html_title(&sanitized).is_none() {
        errors.push("Missing <title> tag.".to_owned());
    }
    if !has_render_surface(&sanitized) {
        errors.push("Missing the required render surface.".to_owned());
    }
    if extract_start_tags(&sanitized, "script").is_empty() {
        errors.push("Missing <script> tag.".to_owned());
    }
    if version.is_none() {
        warnings.push("Missing hypercolor-version metadata.".to_owned());
    }
    if description.is_none() {
        warnings.push("Missing description metadata.".to_owned());
    }
    if author.is_none() {
        warnings.push("Missing publisher metadata.".to_owned());
    }

    InstallPreview {
        author,
        controls,
        description,
        errors,
        file_name: file_name.to_owned(),
        presets,
        title,
        warnings,
    }
}

fn file_stem(file_name: &str) -> String {
    Path::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| file_name.to_owned())
}

fn strip_html_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;

    while let Some(start_rel) = input[cursor..].find("<!--") {
        let start = cursor + start_rel;
        out.push_str(&input[cursor..start]);

        let body_start = start + 4;
        if let Some(end_rel) = input[body_start..].find("-->") {
            cursor = body_start + end_rel + 3;
        } else {
            cursor = input.len();
            break;
        }
    }

    out.push_str(&input[cursor..]);
    out
}

fn extract_start_tags(input: &str, tag_name: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let needle = format!("<{}", tag_name.to_ascii_lowercase());
    let haystack = input.to_ascii_lowercase();
    let mut cursor = 0usize;

    while let Some(start_rel) = haystack[cursor..].find(&needle) {
        let start = cursor + start_rel;
        let tail = &input[start..];
        let Some(end_rel) = tail.find('>') else {
            break;
        };
        tags.push(input[start..start + end_rel + 1].to_owned());
        cursor = start + end_rel + 1;
    }

    tags
}

fn parse_tag_attributes(tag: &str) -> HashMap<String, String> {
    let mut attrs = HashMap::new();
    let trimmed = tag
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim_end_matches('/')
        .trim();
    let body = trimmed
        .find(char::is_whitespace)
        .map_or("", |index| &trimmed[index..])
        .trim();
    let bytes = body.as_bytes();
    let mut idx = 0usize;

    while idx < bytes.len() {
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= bytes.len() {
            break;
        }

        let key_start = idx;
        while idx < bytes.len() {
            let byte = bytes[idx];
            if byte.is_ascii_whitespace() || byte == b'=' || byte == b'/' {
                break;
            }
            idx += 1;
        }
        if idx == key_start {
            idx += 1;
            continue;
        }

        let key = body[key_start..idx].to_ascii_lowercase();
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }

        let mut value = String::new();
        if idx < bytes.len() && bytes[idx] == b'=' {
            idx += 1;
            while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }

            if idx < bytes.len() {
                if matches!(bytes[idx], b'"' | b'\'') {
                    let quote = bytes[idx];
                    idx += 1;
                    let value_start = idx;
                    while idx < bytes.len() && bytes[idx] != quote {
                        idx += 1;
                    }
                    value.push_str(&body[value_start..idx]);
                    if idx < bytes.len() {
                        idx += 1;
                    }
                } else {
                    let value_start = idx;
                    while idx < bytes.len() {
                        let byte = bytes[idx];
                        if byte.is_ascii_whitespace() || byte == b'/' {
                            break;
                        }
                        idx += 1;
                    }
                    value.push_str(&body[value_start..idx]);
                }
            }
        }

        attrs.insert(key, value);
    }

    attrs
}

fn attr_value<'a>(attrs: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    attrs
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn has_render_surface(html: &str) -> bool {
    has_tag_with_id(html, "canvas", "excanvas") || has_tag_with_id(html, "div", "facecontainer")
}

fn has_tag_with_id(html: &str, tag_name: &str, expected_id: &str) -> bool {
    extract_start_tags(html, tag_name).into_iter().any(|tag| {
        parse_tag_attributes(&tag)
            .get("id")
            .is_some_and(|value| value.eq_ignore_ascii_case(expected_id))
    })
}

fn extract_html_title(input: &str) -> Option<String> {
    let lower = input.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open_end = input[start..].find('>')? + start + 1;
    let close_start = lower[open_end..].find("</title>")? + open_end;
    let normalized = normalize_whitespace(&input[open_end..close_start]);
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn normalize_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}
