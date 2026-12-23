//! Toast notification helpers — thin wrappers around leptoaster.

use std::cell::RefCell;
use std::time::Duration;

use hypercolor_leptos_ext::prelude::spawn_timeout;
use leptoaster::{ToastBuilder, ToastLevel, ToastPosition, ToasterContext};
use leptos::prelude::{GetUntracked, Owner, Set, WeakOwner, use_context};

const TOAST_EXPIRY_MS: u32 = 2_500;
const TOAST_EXIT_MS: u64 = 200;
/// Characters a toast shows before it earns extra time on screen.
const TOAST_SHORT_CHARS: usize = 40;
const TOAST_EXTRA_MS_PER_CHAR: u32 = 45;
const TOAST_MAX_EXPIRY_MS: u32 = 8_000;

/// How long a toast stays up: the base time for a short line, plus
/// reading time for each character past that, up to a ceiling.
#[must_use]
pub fn toast_expiry_ms(msg: &str) -> u32 {
    let extra_chars = msg.chars().count().saturating_sub(TOAST_SHORT_CHARS);
    let extra_ms = u32::try_from(extra_chars)
        .unwrap_or(u32::MAX)
        .saturating_mul(TOAST_EXTRA_MS_PER_CHAR);
    TOAST_EXPIRY_MS
        .saturating_add(extra_ms)
        .min(TOAST_MAX_EXPIRY_MS)
}

/// The app's toaster, and the scope that owns it.
#[derive(Clone)]
struct RootToaster {
    toaster: ToasterContext,
    owner: WeakOwner,
}

thread_local! {
    static ROOT_TOASTER: RefCell<Option<RootToaster>> = const { RefCell::new(None) };
}

/// Call this in the scope that provides the toaster.
pub fn install_root_context() {
    let (Some(toaster), Some(owner)) = (use_context::<ToasterContext>(), Owner::current()) else {
        log::warn!("cannot install root toaster without ToasterContext");
        return;
    };
    let owner = owner.downgrade();
    ROOT_TOASTER.with(|root| root.replace(Some(RootToaster { toaster, owner })));
}

pub fn toast_success(msg: &str) {
    toast(msg, ToastLevel::Success);
}

pub fn toast_error(msg: &str) {
    toast(msg, ToastLevel::Error);
}

pub fn toast_info(msg: &str) {
    toast(msg, ToastLevel::Info);
}

fn toast(msg: &str, level: ToastLevel) {
    let Some(toaster) = enqueue(msg, level) else {
        log::warn!("toast without ToasterContext: {msg}");
        return;
    };
    let Some(toast) = toaster.queue.get_untracked().last().cloned() else {
        return;
    };

    schedule_timeout(u64::from(toast_expiry_ms(msg)), move || {
        toast.clear_signal.set(true);

        let toaster = toaster.clone();
        schedule_timeout(TOAST_EXIT_MS, move || {
            toaster.remove(toast.id);
        });
    });
}

/// Puts a toast on screen, owned by the app. Timers read its signal when it
/// expires, and by then the page that raised it can be gone.
#[must_use]
pub fn enqueue(msg: &str, level: ToastLevel) -> Option<ToasterContext> {
    let RootToaster { toaster, owner } = ROOT_TOASTER.with(|root| root.borrow().clone())?;
    owner.upgrade()?.with(|| {
        toaster.toast(
            ToastBuilder::new(msg)
                .with_level(level)
                .with_position(ToastPosition::BottomRight)
                .with_expiry(Some(toast_expiry_ms(msg))),
        );
    });
    Some(toaster)
}

fn schedule_timeout(delay_ms: u64, callback: impl FnOnce() + 'static) {
    if !spawn_timeout(Duration::from_millis(delay_ms), callback) {
        log::warn!("failed to schedule toast timeout");
    }
}
