//! Media producers for user-supplied layer assets.

#[cfg(feature = "media-lottie")]
mod lottie;
mod player;
mod producer;
mod source;
#[cfg(feature = "media-video")]
mod video;

pub use producer::{MediaProducer, MediaProducerError};
pub use source::{AnimationInfo, animation_info};
