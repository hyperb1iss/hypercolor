//! What the owner reads when an effect asks for network access.
//!
//! Pure and DOM-free, so the words that carry the decision are tested.

use hypercolor_types::api::effects::EffectNetworkAccess;
use hypercolor_types::effect_network::{PrivateInput, SiteName};

/// The sites an effect names, as a person would say them.
#[must_use]
pub fn describe_sites(sites: &[SiteName]) -> String {
    listed(
        sites
            .iter()
            .map(|site| match site.as_str().strip_prefix("*.") {
                Some(domain) => format!("any site ending in .{domain}"),
                None => site.to_string(),
            })
            .collect(),
    )
}

/// What allowing the effect could give away, or `None` when it reads
/// nothing private.
#[must_use]
pub fn describe_exposure(private_inputs: &[PrivateInput]) -> Option<String> {
    let things: Vec<_> = private_inputs
        .iter()
        .map(|input| {
            match input {
                PrivateInput::Keyboard => "what you type",
                PrivateInput::Screen => "what's on your screen",
                PrivateInput::Audio => "the sound it hears",
                PrivateInput::Media => "what you're playing",
            }
            .to_owned()
        })
        .collect();
    (!things.is_empty()).then(|| format!("It could also send them {}.", listed(things)))
}

/// Where this session can answer an effect's question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerFrom {
    Here,
    /// The page has no credential to present.
    App,
    /// A Remote session: only the installation itself opens the network.
    Installation,
}

/// The question, or the state of an answer already given.
#[must_use]
pub fn network_access_message(access: &EffectNetworkAccess, answer: AnswerFrom) -> String {
    let sites = describe_sites(&access.sites);
    if access.allowed {
        return format!("This effect can use {sites}.");
    }
    let mut message = format!("This effect wants to use {sites}.");
    if let Some(exposure) = describe_exposure(&access.private_inputs) {
        message.push(' ');
        message.push_str(&exposure);
    }
    message.push_str(match answer {
        AnswerFrom::Here => "",
        AnswerFrom::App => " Allow it from the Hypercolor app.",
        AnswerFrom::Installation => " Allow it on the installation itself.",
    });
    message
}

fn listed(mut items: Vec<String>) -> String {
    let Some(last) = items.pop() else {
        return String::new();
    };
    if items.is_empty() {
        last
    } else {
        format!("{} and {last}", items.join(", "))
    }
}
