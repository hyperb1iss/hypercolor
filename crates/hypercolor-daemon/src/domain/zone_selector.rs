//! Naming a lighting zone in a request, by id or by name.
//!
//! Every transport finds a zone the same way and renders its own refusal.

use hypercolor_types::api::scene::ZoneResource;
use hypercolor_types::scene::{ZoneId, ZoneRole};

use crate::domain::DomainError;
use crate::domain::scene_tree::{SceneTreeContext, read_document};

/// How a selector may name a zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneMatch {
    /// An exact id, or an exact name in any case. A part of a name is
    /// refused with a suggestion, so a stored request never drifts to
    /// another zone when the one it named is renamed or deleted.
    Exact,
    /// An exact id or name, or else a unique part of a name.
    Partial,
}

/// A lighting zone a selector could have named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneCandidate {
    /// The zone's id.
    pub id: ZoneId,
    /// The zone's name.
    pub name: String,
}

/// Why a selector names no one lighting zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneSelectorError {
    /// No lighting zone has that id or name.
    NoMatch {
        /// The selector, trimmed.
        query: String,
        /// Every lighting zone, in scene order.
        candidates: Vec<ZoneCandidate>,
        /// The one zone whose name contains the selector, when there is one.
        suggestion: Option<String>,
    },
    /// Several lighting zones match.
    Ambiguous {
        /// The selector, trimmed.
        query: String,
        /// The zones that match, in scene order.
        candidates: Vec<ZoneCandidate>,
    },
    /// It names a screen's display zone.
    Screen {
        /// The display zone's name.
        name: String,
    },
}

impl std::fmt::Display for ZoneSelectorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = |candidates: &[ZoneCandidate]| {
            candidates
                .iter()
                .map(|zone| zone.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        match self {
            Self::NoMatch {
                query, candidates, ..
            } if candidates.is_empty() => write!(
                f,
                "no zone matches '{query}'; the live scene has no lighting zones"
            ),
            Self::NoMatch {
                query,
                candidates,
                suggestion,
            } => {
                write!(f, "no zone matches '{query}'")?;
                if let Some(name) = suggestion {
                    write!(f, " (did you mean '{name}'?)")?;
                }
                write!(f, "; zones: {}", names(candidates))
            }
            Self::Ambiguous { query, candidates } => {
                write!(f, "zone '{query}' is ambiguous: {}", names(candidates))
            }
            Self::Screen { name } => write!(
                f,
                "'{name}' is a screen's display zone, not a lighting zone"
            ),
        }
    }
}

/// Find the lighting zone a selector names among a scene's zones.
///
/// A selector that parses as an id is one, in any spelling a path takes, and
/// is never read as a name. Both modes compare a name case-insensitively with
/// both sides trimmed. [`ZoneMatch::Partial`] then
/// accepts a unique part of a name; [`ZoneMatch::Exact`] only names it as a
/// suggestion. Display zones are never picked, since every screen has one
/// and several share a name; one named exactly is refused with that reason.
///
/// # Errors
///
/// [`ZoneSelectorError`] when the selector names no one lighting zone.
pub fn select_zone<'a>(
    query: &str,
    zones: &'a [ZoneResource],
    mode: ZoneMatch,
) -> Result<&'a ZoneResource, ZoneSelectorError> {
    let query = query.trim();
    let key = name_key(query);
    let (lighting, screens): (Vec<&ZoneResource>, Vec<&ZoneResource>) = zones
        .iter()
        .partition(|zone| zone.role != ZoneRole::Display);

    let id = query.parse().ok().map(ZoneId);
    if let Some(zone) = lighting.iter().find(|zone| Some(zone.id) == id) {
        return Ok(zone);
    }
    let named = |matches: &dyn Fn(&str) -> bool| {
        lighting
            .iter()
            .copied()
            .filter(|zone| id.is_none() && matches(&name_key(&zone.name)))
            .collect::<Vec<_>>()
    };
    if let Some(zone) = single(query, &named(&|name| name == key))? {
        return Ok(zone);
    }
    if let Some(screen) = screens.iter().find(|zone| match id {
        Some(id) => zone.id == id,
        None => name_key(&zone.name) == key,
    }) {
        return Err(ZoneSelectorError::Screen {
            name: screen.name.clone(),
        });
    }

    let partial = named(&|name| !key.is_empty() && name.contains(&key));
    let suggestion = match (mode, partial.as_slice()) {
        (ZoneMatch::Partial, _) => {
            if let Some(zone) = single(query, &partial)? {
                return Ok(zone);
            }
            None
        }
        (ZoneMatch::Exact, [zone]) => Some(zone.name.clone()),
        (ZoneMatch::Exact, _) => None,
    };
    Err(ZoneSelectorError::NoMatch {
        query: query.to_owned(),
        candidates: candidates(&lighting),
        suggestion,
    })
}

/// The lighting zones a list of selectors names exactly, each one once
/// however often it is named, in the order they are first named.
///
/// # Errors
///
/// As [`select_zone`], for the first selector that names no one zone.
pub fn select_zones<'a>(
    queries: impl IntoIterator<Item = &'a str>,
    zones: &[ZoneResource],
) -> Result<Vec<ZoneId>, ZoneSelectorError> {
    let mut selected = Vec::new();
    for query in queries {
        let id = select_zone(query, zones, ZoneMatch::Exact)?.id;
        if !selected.contains(&id) {
            selected.push(id);
        }
    }
    Ok(selected)
}

/// The zones a request's optional `zones` names, as [`select_zones`] reads
/// them, or `None` when it has none and so means every zone.
///
/// # Errors
///
/// [`DomainError::Validation`] on `zones` for a selector that names no one
/// lighting zone.
pub async fn requested_zones(
    ctx: &SceneTreeContext,
    zones: Option<&[String]>,
) -> Result<Option<Vec<ZoneId>>, DomainError> {
    let Some(zones) = zones else {
        return Ok(None);
    };
    let document = read_document(ctx).await?;
    select_zones(zones.iter().map(String::as_str), &document.zones)
        .map(Some)
        .map_err(|error| DomainError::validation_field("zones", error.to_string()))
}

/// The one zone in `matches`, `None` when there are none, or an ambiguity
/// naming them in scene order.
fn single<'a>(
    query: &str,
    matches: &[&'a ZoneResource],
) -> Result<Option<&'a ZoneResource>, ZoneSelectorError> {
    match matches {
        [] => Ok(None),
        [zone] => Ok(Some(*zone)),
        many => Err(ZoneSelectorError::Ambiguous {
            query: query.to_owned(),
            candidates: candidates(many),
        }),
    }
}

fn candidates(zones: &[&ZoneResource]) -> Vec<ZoneCandidate> {
    zones
        .iter()
        .map(|zone| ZoneCandidate {
            id: zone.id,
            name: zone.name.clone(),
        })
        .collect()
}

/// A zone name as uniqueness compares it: trimmed, in one case.
fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}
