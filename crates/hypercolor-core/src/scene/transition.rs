//! Immutable scene transition plans and color interpolation.

use std::sync::Arc;

use hypercolor_types::canvas::{LinearRgba, Oklab};
use hypercolor_types::scene::{ColorInterpolation, SceneId, TransitionSpec, ZoneId};

// ── TransitionScope ────────────────────────────────────────────────────

/// The part of the rig a scene transition moves.
///
/// A zone takes part when the scene that owns it changes. Everything that
/// belongs to no zone, the unassigned outputs and the screens no zone
/// places, takes part when the scene that speaks for the rig changes: the
/// one that owns the primary zone. What is left out shows exactly what it
/// would with no transition running. Cloning is cheap.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TransitionScope {
    /// Every zone and everything outside one.
    #[default]
    WholeRig,
    /// Some zones, and with `rig` everything outside a zone. Built with
    /// [`TransitionScope::zones`].
    Zones { zones: Arc<[ZoneId]>, rig: bool },
}

impl TransitionScope {
    /// The scope of a transition that changes the owner of `zones`. `rig` is
    /// whether the primary zone is one of them.
    #[must_use]
    pub fn zones(zones: impl IntoIterator<Item = ZoneId>, rig: bool) -> Self {
        let mut zones = zones.into_iter().collect::<Vec<_>>();
        zones.sort_unstable();
        zones.dedup();
        Self::Zones {
            zones: zones.into(),
            rig,
        }
    }

    /// Whether `zone` takes part.
    #[must_use]
    pub fn includes(&self, zone: ZoneId) -> bool {
        match self {
            Self::WholeRig => true,
            Self::Zones { zones, .. } => zones.contains(&zone),
        }
    }

    /// Whether what belongs to no zone takes part.
    #[must_use]
    pub const fn includes_rig(&self) -> bool {
        match self {
            Self::WholeRig => true,
            Self::Zones { rig, .. } => *rig,
        }
    }

    /// Everything that takes part in either scope.
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        match (self, other) {
            (
                Self::Zones { zones, rig },
                Self::Zones {
                    zones: others,
                    rig: other_rig,
                },
            ) => Self::zones(
                zones.iter().chain(others.iter()).copied(),
                *rig || *other_rig,
            ),
            _ => Self::WholeRig,
        }
    }
}

// ── TransitionPlan ─────────────────────────────────────────────────────

/// Commit-stable instructions for a render-local scene transition.
#[derive(Debug, Clone)]
pub struct TransitionPlan {
    /// Stable activation identity used to reconcile render-local progress.
    pub epoch: u64,
    /// Scene being transitioned away from.
    pub from_scene: SceneId,
    /// Scene being transitioned toward.
    pub to_scene: SceneId,
    /// Authored duration, easing, and color-space policy.
    pub spec: TransitionSpec,
    /// The part of the rig that changes owner.
    pub scope: TransitionScope,
}

impl TransitionPlan {
    /// Create one immutable activation plan that moves the whole rig.
    #[must_use]
    pub fn new(epoch: u64, from_scene: SceneId, to_scene: SceneId, spec: TransitionSpec) -> Self {
        Self {
            epoch,
            from_scene,
            to_scene,
            spec,
            scope: TransitionScope::WholeRig,
        }
    }

    /// Move `scope` and leave the rest of the rig alone.
    #[must_use]
    pub fn with_scope(self, scope: TransitionScope) -> Self {
        Self { scope, ..self }
    }

    /// Return the stable identity used by render-local frame state.
    #[must_use]
    pub const fn identity(&self) -> TransitionIdentity {
        TransitionIdentity {
            epoch: self.epoch,
            from_scene: self.from_scene,
            to_scene: self.to_scene,
        }
    }
}

/// Identity of one admitted scene activation transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransitionIdentity {
    pub epoch: u64,
    pub from_scene: SceneId,
    pub to_scene: SceneId,
}

/// Scalar linear interpolation.
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a.mul_add(1.0 - t, b * t)
}

/// Interpolate two colors in Oklab perceptual space.
///
/// `t = 0.0` returns `a`, `t = 1.0` returns `b`.
#[must_use]
pub fn interpolate_oklab(a: &LinearRgba, b: &LinearRgba, t: f32) -> LinearRgba {
    let a_lab = a.to_oklab();
    let b_lab = b.to_oklab();
    let mixed = Oklab::new(
        lerp(a_lab.l, b_lab.l, t),
        lerp(a_lab.a, b_lab.a, t),
        lerp(a_lab.b, b_lab.b, t),
        lerp(a_lab.alpha, b_lab.alpha, t),
    );
    mixed.to_linear()
}

/// Interpolate two colors in linear sRGB space.
///
/// `t = 0.0` returns `a`, `t = 1.0` returns `b`.
#[must_use]
pub fn interpolate_srgb(a: &LinearRgba, b: &LinearRgba, t: f32) -> LinearRgba {
    a.lerp(*b, t)
}

/// Interpolate two colors using the specified color space.
#[must_use]
pub fn interpolate_color(
    a: &LinearRgba,
    b: &LinearRgba,
    t: f32,
    space: &ColorInterpolation,
) -> LinearRgba {
    match space {
        ColorInterpolation::Oklab => interpolate_oklab(a, b, t),
        ColorInterpolation::Srgb => interpolate_srgb(a, b, t),
    }
}
