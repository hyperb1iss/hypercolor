//! The files that hold the owner's answers about what may use the network.

use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::domain::DomainError;
use crate::persistence::{serialize_json_pretty, write_atomic};

/// Read the answers in `file`. One that cannot be read allows nothing: the
/// owner is asked again rather than guessed at.
pub(super) fn read<T: DeserializeOwned + Default>(file: &Path) -> T {
    let error = match std::fs::read(file) {
        Ok(raw) => match serde_json::from_slice(&raw) {
            Ok(answers) => return answers,
            Err(error) => anyhow::Error::from(error),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(error) => error.into(),
    };
    tracing::warn!(
        path = %file.display(),
        %error,
        "Could not read the owner's answers about network access; allowing nothing"
    );
    T::default()
}

/// Save `answers`.
///
/// A write that fails is tried again in the background until it lands. An
/// answer that only counts once it is saved must not arrive that way, so
/// `or_keep` gives the answers to save in its place.
pub(super) fn save<T: Serialize>(
    file: &Path,
    answers: &T,
    or_keep: Option<&T>,
) -> Result<(), DomainError> {
    write(file, answers).inspect_err(|_| {
        if let Some(Err(error)) = or_keep.map(|kept| write(file, kept)) {
            tracing::warn!(
                path = %file.display(),
                %error,
                "Could not save the owner's answers about network access yet"
            );
        }
    })
}

fn write<T: Serialize>(file: &Path, answers: &T) -> Result<(), DomainError> {
    let payload =
        serialize_json_pretty(answers).map_err(|error| DomainError::Internal(error.into()))?;
    write_atomic(file, &payload).map_err(|error| DomainError::Internal(error.into()))
}
