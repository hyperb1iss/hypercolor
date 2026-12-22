//! The phone layout signal's breakpoint and its no-context default.

use hypercolor_ui::viewport::{NARROW_MEDIA_QUERY, PHONE_MEDIA_QUERY, is_phone_layout};
use leptos::prelude::*;

#[test]
fn the_phone_query_matches_the_md_boundary() {
    // Tailwind's `max-md:` variant compiles to the same range, so CSS and
    // the mount-time signal agree on which side of 768px a viewport is.
    assert_eq!(PHONE_MEDIA_QUERY, "(width < 48rem)");
}

#[test]
fn the_narrow_query_covers_tablets_and_leaves_laptops_alone() {
    // 1120px: an 820px tablet is inside, a 1280px laptop is not.
    assert_eq!(NARROW_MEDIA_QUERY, "(width < 70rem)");
}

#[test]
fn without_the_root_context_the_desktop_layout_is_assumed() {
    let owner = Owner::new();
    owner.with(|| {
        assert!(!is_phone_layout().get_untracked());
    });
}
