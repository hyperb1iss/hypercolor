//! What closes an open menu in a real browser.
#![cfg(target_arch = "wasm32")]

use hypercolor_ui::components::silk_select::SilkSelect;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

fn menu(label: &'static str) -> impl IntoView {
    let options = vec![
        ("audio".to_owned(), "Audio".to_owned()),
        ("network".to_owned(), "Network".to_owned()),
    ];
    view! {
        <SilkSelect
            value=Signal::stored("audio".to_owned())
            options=Signal::stored(options)
            on_change=Callback::new(|_: String| ())
            aria_label=label
        />
    }
}

fn element(selector: &str) -> web_sys::HtmlElement {
    document()
        .query_selector(selector)
        .expect("a valid selector")
        .unwrap_or_else(|| panic!("no {selector} on the page"))
        .unchecked_into()
}

/// Long enough for a scroll to reach its listeners, which wait for a frame.
async fn settle() {
    let delay = js_sys::Promise::new(&mut |resolve, _| {
        window()
            .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 100)
            .expect("a timer");
    });
    JsFuture::from(delay).await.expect("the timer fires");
}

fn open_menus() -> u32 {
    document()
        .query_selector_all("[role=option]")
        .expect("a valid selector")
        .length()
}

#[wasm_bindgen_test]
async fn a_menu_closes_only_when_its_button_scrolls_away() {
    let mounted = leptos::mount::mount_to(document().body().expect("a body"), || {
        view! {
            <header>{menu("In the header")}</header>
            <main id="page" style="height: 120px; overflow-y: auto">
                {menu("In the page")}
                <div style="height: 2000px"></div>
            </main>
        }
    });
    let page = element("#page");

    element("[aria-label=\"In the header\"]").click();
    settle().await;
    assert_eq!(open_menus(), 2, "the header's menu is open");
    page.set_scroll_top(40);
    settle().await;
    assert_eq!(open_menus(), 2, "the page scrolled, the header did not");
    element("[aria-label=\"In the header\"]").click();
    settle().await;
    assert_eq!(open_menus(), 0);

    element("[aria-label=\"In the page\"]").click();
    settle().await;
    assert_eq!(open_menus(), 2, "the page's menu is open");
    page.set_scroll_top(80);
    settle().await;
    assert_eq!(open_menus(), 0, "its button moved from under it");
    drop(mounted);
}
