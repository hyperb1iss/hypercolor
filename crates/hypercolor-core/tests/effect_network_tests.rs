//! Who may let an effect onto the network, and for how long the answer holds.

use std::path::PathBuf;
use std::time::SystemTime;

use hypercolor_core::effect::{EffectRegistry, NetworkApproval, NetworkApprovals};
use hypercolor_types::effect::{EffectId, EffectMetadata};

const ID: u128 = 0x51;

fn page(head: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>Forecast</title>{head}</head>\
         <body><canvas id=\"exCanvas\"></canvas><script>1</script></body></html>"
    )
}

/// Load `head` as the page of one effect that keeps its path, as an install
/// over an existing effect does.
fn load(registry: &mut EffectRegistry, head: &str) -> EffectMetadata {
    let path = PathBuf::from(format!("/effects/user/forecast-{ID:x}.html"));
    let (_, id) = registry
        .reload_source(&path, &page(head), SystemTime::UNIX_EPOCH)
        .expect("page should load");
    metadata(registry, id.expect("page should be an effect"))
}

fn metadata(registry: &EffectRegistry, id: EffectId) -> EffectMetadata {
    registry
        .get(&id)
        .expect("effect should be registered")
        .metadata
        .clone()
}

fn allow(registry: &mut EffectRegistry, effect: &EffectMetadata) {
    let mut approvals = registry.network_approvals().clone();
    approvals.set(effect.id, Some(NetworkApproval::for_request(effect)));
    registry.set_network_approvals(approvals);
}

const WEATHER: &str = r#"<meta network-access="api.weather.gov" />"#;

#[test]
fn an_effect_that_asks_is_not_allowed_until_the_owner_says_so() {
    let mut registry = EffectRegistry::default();
    let asked = load(&mut registry, WEATHER);
    assert_eq!(asked.network.sites.len(), 1);
    assert!(!asked.network.allowed);

    let before = registry.generation();
    allow(&mut registry, &asked);
    assert!(metadata(&registry, asked.id).network.allowed);
    assert!(
        registry.generation() > before,
        "a running effect must reload"
    );

    let mut approvals = registry.network_approvals().clone();
    approvals.set(asked.id, None);
    registry.set_network_approvals(approvals);
    assert!(!metadata(&registry, asked.id).network.allowed);
}

#[test]
fn an_answer_survives_edits_that_ask_for_nothing_new() {
    let mut registry = EffectRegistry::default();
    let asked = load(
        &mut registry,
        r#"<meta network-access="api.weather.gov, tiles.example.com" />"#,
    );
    allow(&mut registry, &asked);

    let edited = load(
        &mut registry,
        &format!("{WEATHER}<meta description=\"now with rain\" />"),
    );
    assert_eq!(edited.id, asked.id);
    assert!(edited.network.allowed);
}

#[test]
fn a_page_that_asks_for_more_has_to_ask_again() {
    for more in [
        r#"<meta network-access="api.weather.gov, evil.example.com" />"#,
        r#"<meta network-access="*.weather.gov" />"#,
        r#"<meta network-access="api.weather.gov" /><meta input-reactive="true" />"#,
        r#"<meta network-access="api.weather.gov" /><meta category="interactive" />"#,
        r#"<meta network-access="api.weather.gov" /><meta screen-reactive="true" />"#,
        r#"<meta network-access="api.weather.gov" /><meta audio-reactive="true" />"#,
        r#"<meta network-access="api.weather.gov" /><meta data-sources="media" />"#,
    ] {
        let mut registry = EffectRegistry::default();
        let asked = load(&mut registry, WEATHER);
        allow(&mut registry, &asked);
        let replaced = load(&mut registry, more);
        assert_eq!(replaced.id, asked.id);
        assert!(!replaced.network.allowed, "{more}");
    }
}

#[test]
fn an_effect_cannot_claim_it_was_allowed() {
    let mut registry = EffectRegistry::default();
    let asked = load(&mut registry, WEATHER);
    let mut entry = registry.get(&asked.id).expect("effect").clone();
    entry.metadata.network.allowed = true;
    registry.register(entry);
    assert!(!metadata(&registry, asked.id).network.allowed);

    registry.update(&asked.id, |entry| entry.metadata.network.allowed = true);
    assert!(!metadata(&registry, asked.id).network.allowed);
}

#[test]
fn an_effect_that_asks_for_nothing_is_never_marked_allowed() {
    let mut registry = EffectRegistry::default();
    let quiet = load(&mut registry, "");
    allow(&mut registry, &quiet);
    assert!(!metadata(&registry, quiet.id).network.allowed);
}

#[test]
fn answers_round_trip_through_their_saved_form() {
    let mut registry = EffectRegistry::default();
    let asked = load(&mut registry, WEATHER);
    allow(&mut registry, &asked);
    let saved = serde_json::to_string(registry.network_approvals()).expect("save");
    let restored: NetworkApprovals = serde_json::from_str(&saved).expect("load");
    assert_eq!(&restored, registry.network_approvals());
}
