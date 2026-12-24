use hypercolor_types::api::effects::EffectNetworkAccess;
use hypercolor_types::effect_network::{PrivateInput, SiteName};
use hypercolor_ui::network_access::network_access_message;

fn access(sites: &[&str], private_inputs: &[PrivateInput], allowed: bool) -> EffectNetworkAccess {
    EffectNetworkAccess {
        sites: sites
            .iter()
            .map(|site| site.parse::<SiteName>().expect("site"))
            .collect(),
        private_inputs: private_inputs.to_vec(),
        allowed,
    }
}

#[test]
fn the_question_names_every_site() {
    assert_eq!(
        network_access_message(&access(&["api.weather.gov"], &[], false), false),
        "This effect wants to use api.weather.gov."
    );
    assert_eq!(
        network_access_message(
            &access(&["*.tile.org", "a.example", "b.example"], &[], false),
            false
        ),
        "This effect wants to use any site ending in .tile.org, a.example and b.example."
    );
}

#[test]
fn the_question_says_what_could_be_sent() {
    let reads = access(
        &["a.example"],
        &[PrivateInput::Keyboard, PrivateInput::Screen],
        false,
    );
    assert_eq!(
        network_access_message(&reads, false),
        "This effect wants to use a.example. It could also send them what you type and what's on \
         your screen."
    );
}

#[test]
fn a_browser_that_cannot_answer_says_where_to() {
    let message = network_access_message(&access(&["a.example"], &[], false), true);
    assert!(
        message.ends_with("Allow it from the Hypercolor app."),
        "{message}"
    );
}

#[test]
fn an_answer_already_given_is_stated() {
    assert_eq!(
        network_access_message(&access(&["a.example"], &[PrivateInput::Audio], true), false),
        "This effect can use a.example."
    );
}
