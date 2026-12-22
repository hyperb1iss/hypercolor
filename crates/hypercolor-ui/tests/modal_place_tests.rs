//! Which of several open dialogs answers the keyboard.

use hypercolor_ui::components::modal::ModalPlace;

#[test]
fn only_the_dialog_opened_last_is_on_top() {
    let dialog = ModalPlace::open();
    assert!(dialog.is_on_top());

    let palette = ModalPlace::open();
    assert!(palette.is_on_top());
    assert!(!dialog.is_on_top());

    palette.close();
    assert!(dialog.is_on_top());
    dialog.close();
}

#[test]
fn a_dialog_that_closes_under_another_leaves_it_on_top() {
    let under = ModalPlace::open();
    let over = ModalPlace::open();
    under.close();
    assert!(over.is_on_top());
    assert!(!under.is_on_top());
    over.close();
}
