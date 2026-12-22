//! Media producers for user-supplied layer assets.

#[cfg(feature = "media-lottie")]
mod lottie;
mod player;
mod producer;
mod source;
mod video;

pub(crate) use player::FrameTime;
pub use producer::{MediaProducer, MediaProducerError};
pub use source::{AnimationInfo, animation_info};
