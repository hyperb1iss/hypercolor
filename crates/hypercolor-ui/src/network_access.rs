//! What the owner reads when an effect asks for network access, or when a web
//! viewport is pointed at an address at home.
//!
//! Pure and DOM-free, so the words that carry the decision are tested.

use hypercolor_types::api::effects::{EffectNetworkAccess, WebViewportHomeAddresses};
use hypercolor_types::effect_network::{PrivateInput, SiteName};
use hypercolor_types::home_address::HomeAddress;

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
    message.push_str(where_to_answer(answer));
    message
}

const fn where_to_answer(answer: AnswerFrom) -> &'static str {
    match answer {
        AnswerFrom::Here => "",
        AnswerFrom::App => " Allow it from the Hypercolor app.",
        AnswerFrom::Installation => " Allow it on the installation itself.",
    }
}

/// What a web viewport's controls say about one address at home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeAddressNotice {
    /// The viewport is refused it, and the owner can allow it.
    Asking(HomeAddress),
    /// The owner allowed it.
    Allowed(HomeAddress),
    /// Hypercolor itself answers there, so nobody can allow it.
    OwnApi(HomeAddress),
}

impl HomeAddressNotice {
    #[must_use]
    pub const fn address(&self) -> &HomeAddress {
        match self {
            Self::Asking(address) | Self::Allowed(address) | Self::OwnApi(address) => address,
        }
    }

    /// The question, or the state of an answer already given.
    #[must_use]
    pub fn message(&self, answer: AnswerFrom) -> String {
        match self {
            Self::Asking(address) => format!(
                "{address} is on your home network. If you allow it, any page at that address can \
                 be shown on your lights and seen by anyone who can control them.{}",
                where_to_answer(answer)
            ),
            Self::Allowed(address) => {
                format!("Web viewports can show {address}, which is on your home network.")
            }
            Self::OwnApi(address) => {
                format!("{address} belongs to Hypercolor itself, so it can't be shown here.")
            }
        }
    }
}

impl HomeAddressNotice {
    /// Why the viewport shows nothing, to follow its name.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        match self {
            Self::Asking(address) => Some(format!(
                " can't show {address} until you allow it. The question is under its URL."
            )),
            Self::OwnApi(address) => Some(format!(
                " can't show {address}, which belongs to Hypercolor itself. Give it another URL."
            )),
            Self::Allowed(_) => None,
        }
    }
}

/// What to tell the owner, the refused address first.
#[must_use]
pub fn home_address_notices(addresses: &WebViewportHomeAddresses) -> Vec<HomeAddressNotice> {
    let refused = addresses.refused.iter().map(|refused| {
        let address = refused.address.clone();
        if refused.can_allow {
            HomeAddressNotice::Asking(address)
        } else {
            HomeAddressNotice::OwnApi(address)
        }
    });
    let allowed = addresses
        .allowed
        .iter()
        .cloned()
        .map(HomeAddressNotice::Allowed);
    refused.chain(allowed).collect()
}

/// The part of a web viewport's URL that names a site. The rest can hold a
/// password or a token, so it stays out of the request about the site.
#[must_use]
pub fn viewport_site(url: &str) -> String {
    let url = url.trim();
    let (scheme, rest) = url
        .find("://")
        .map_or(("", url), |end| url.split_at(end + "://".len()));
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let site = authority
        .rsplit_once('@')
        .map_or(authority, |(_, site)| site);
    if site.is_empty() {
        String::new()
    } else {
        format!("{scheme}{site}")
    }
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
