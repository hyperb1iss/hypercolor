use hypercolor_ui::toasts::{enqueue, install_root_context};
use leptoaster::{ToastLevel, provide_toaster};
use leptos::prelude::{GetUntracked, Owner};

/// A scan reports its end from an effect on the Devices page, and people
/// leave the page while the toast is still up.
#[test]
fn a_toast_outlives_the_page_that_raised_it() {
    let app = Owner::new();
    app.with(|| {
        provide_toaster();
        install_root_context();
    });

    let page = app.child();
    let toaster = page
        .with(|| enqueue("Scan finished", ToastLevel::Info))
        .expect("the app has a toaster");
    page.cleanup();

    let queue = toaster.queue.get_untracked();
    let toast = queue.last().expect("the toast is still up");
    assert_eq!(
        toast.clear_signal.try_get_untracked(),
        Some(false),
        "its expiry timer can still read it"
    );
}
