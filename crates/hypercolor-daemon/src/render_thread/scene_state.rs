use hypercolor_core::scene::{TransitionIdentity, TransitionPlan, TransitionScope};
use hypercolor_core::spatial::SpatialEngine;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TransitionFrame {
    pub(crate) progress: f32,
    pub(crate) eased_progress: f32,
    /// Whether LEDs wait for the incoming scene's own content. Not once the
    /// wait for it has run out: they take what the scene shows without it.
    pub(crate) awaits_content: bool,
    /// The part of the rig the transition moves.
    pub(crate) scope: TransitionScope,
}

/// How long a transition waits for the incoming scene's first colors. A
/// scene that shows none by then fades in without them, so one that never
/// loads cannot freeze the lights.
const INCOMING_COLORS_WAIT_SECS: f32 = 2.0;

/// The clock every part of a transition reads: LEDs, zone brightness, screens
/// and previews. It holds at 0, where each shows the outgoing scene exactly,
/// until the incoming scene has colors, and then runs the full duration.
#[derive(Debug, Clone, Default)]
pub(crate) struct FrameState {
    transition_identity: Option<TransitionIdentity>,
    /// The plan's scope, with that of every transition it interrupted.
    scope: TransitionScope,
    transition_progress: f32,
    wait_left_secs: f32,
    has_colors: bool,
    /// The scope of every plan, for a test whose scene manager gives none.
    #[cfg(test)]
    pub(crate) scope_for_test: Option<TransitionScope>,
}

impl FrameState {
    pub(crate) fn reconcile(
        &mut self,
        plan: Option<&TransitionPlan>,
        delta_secs: f32,
    ) -> Option<TransitionFrame> {
        let Some(plan) = plan else {
            self.transition_identity = None;
            self.transition_progress = 0.0;
            return None;
        };

        let identity = plan.identity();
        if self.transition_identity != Some(identity) {
            // What an unfinished transition was still moving goes on from
            // where it is, with this one. Left out, it would jump to its end.
            let interrupts = self.transition_identity.is_some() && self.transition_progress < 1.0;
            let scope = plan.scope.clone();
            #[cfg(test)]
            let scope = self.scope_for_test.clone().unwrap_or(scope);
            self.scope = if interrupts {
                scope.union(&self.scope)
            } else {
                scope
            };
            self.transition_identity = Some(identity);
            self.transition_progress = 0.0;
            self.wait_left_secs = INCOMING_COLORS_WAIT_SECS;
            self.has_colors = false;
        }

        if plan.spec.duration_ms == 0 {
            self.transition_progress = 1.0;
        } else if !self.has_colors && self.wait_left_secs > 0.0 {
            self.wait_left_secs -= delta_secs;
        } else {
            #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
            let duration_secs = plan.spec.duration_ms as f64 / 1000.0;
            #[allow(clippy::cast_possible_truncation, clippy::as_conversions)]
            let increment = (f64::from(delta_secs) / duration_secs) as f32;
            self.transition_progress = (self.transition_progress + increment).clamp(0.0, 1.0);
        }

        if self.transition_progress >= 1.0 {
            return None;
        }

        Some(TransitionFrame {
            progress: self.transition_progress,
            eased_progress: plan.spec.easing.apply(self.transition_progress),
            awaits_content: self.has_colors || self.wait_left_secs > 0.0,
            scope: self.scope.clone(),
        })
    }

    /// The incoming scene has colors: the transition runs from the next frame.
    pub(crate) fn note_incoming_colors(&mut self) {
        self.has_colors = true;
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RenderSceneState {
    spatial_engine: SpatialEngine,
    screen_capture_configured: bool,
    frame_state: FrameState,
}

impl RenderSceneState {
    pub(crate) fn new(spatial_engine: SpatialEngine, screen_capture_configured: bool) -> Self {
        Self {
            spatial_engine,
            screen_capture_configured,
            frame_state: FrameState::default(),
        }
    }

    pub(crate) fn replace_spatial_engine(&mut self, spatial_engine: SpatialEngine) {
        self.spatial_engine = spatial_engine;
    }

    pub(crate) fn set_screen_capture_configured(&mut self, configured: bool) {
        self.screen_capture_configured = configured;
    }

    pub(crate) fn spatial_engine(&self) -> &SpatialEngine {
        &self.spatial_engine
    }

    pub(crate) fn screen_capture_configured(&self) -> bool {
        self.screen_capture_configured
    }

    pub(crate) fn frame_state_mut(&mut self) -> &mut FrameState {
        &mut self.frame_state
    }
}

#[cfg(test)]
mod tests {
    use hypercolor_core::scene::{TransitionPlan, TransitionScope};
    use hypercolor_types::scene::{
        ColorInterpolation, EasingFunction, SceneId, TransitionSpec, ZoneId,
    };

    use super::FrameState;

    fn plan_with(
        epoch: u64,
        from_scene: SceneId,
        to_scene: SceneId,
        duration_ms: u64,
        easing: EasingFunction,
    ) -> TransitionPlan {
        TransitionPlan::new(
            epoch,
            from_scene,
            to_scene,
            TransitionSpec {
                duration_ms,
                easing,
                color_interpolation: ColorInterpolation::Srgb,
            },
        )
    }

    /// The state on the first frame of `plan`, whose scene has colors.
    fn running(plan: &TransitionPlan) -> FrameState {
        let mut state = FrameState::default();
        begin(&mut state, plan);
        state
    }

    fn begin(state: &mut FrameState, plan: &TransitionPlan) {
        let frame = state
            .reconcile(Some(plan), 0.25)
            .expect("the transition should begin");
        assert_eq!(frame.progress, 0.0, "nothing moves before the colors");
        state.note_incoming_colors();
    }

    fn plan(epoch: u64) -> TransitionPlan {
        plan_with(
            epoch,
            SceneId::new(),
            SceneId::new(),
            1_000,
            EasingFunction::Linear,
        )
    }

    #[test]
    fn frame_state_preserves_progress_only_for_the_same_transition_plan() {
        let from_scene = SceneId::new();
        let to_scene = SceneId::new();
        let first = plan_with(1, from_scene, to_scene, 1_000, EasingFunction::Linear);
        let mut state = running(&first);
        for progress in [0.25, 0.5] {
            let frame = state
                .reconcile(Some(&first), 0.25)
                .expect("the same plan should retain progress");
            assert_eq!(frame.progress, progress);
        }

        let replacement = plan_with(2, from_scene, to_scene, 1_000, EasingFunction::Linear);
        begin(&mut state, &replacement);
        let replacement_frame = state
            .reconcile(Some(&replacement), 0.25)
            .expect("replacement plan should start independently");
        assert_eq!(replacement_frame.progress, 0.25);
    }

    #[test]
    fn frame_state_identity_includes_transition_endpoints() {
        let from_scene = SceneId::new();
        let first = plan_with(1, from_scene, SceneId::new(), 1_000, EasingFunction::Linear);
        let mut state = running(&first);
        assert_eq!(
            state
                .reconcile(Some(&first), 0.5)
                .expect("first transition should be active")
                .progress,
            0.5
        );

        let replacement = plan_with(1, from_scene, SceneId::new(), 1_000, EasingFunction::Linear);
        begin(&mut state, &replacement);
    }

    #[test]
    fn frame_state_applies_easing_to_exact_render_local_progress() {
        let transition = plan_with(
            1,
            SceneId::new(),
            SceneId::new(),
            1_000,
            EasingFunction::EaseIn,
        );
        let mut state = running(&transition);
        let frame = state
            .reconcile(Some(&transition), 0.25)
            .expect("transition should be active");
        assert_eq!(frame.progress, 0.25);
        assert_eq!(frame.eased_progress, 0.015_625);
    }

    #[test]
    fn completed_or_absent_transition_has_no_frame_projection() {
        let transition = plan(1);
        let mut state = running(&transition);
        assert!(state.reconcile(Some(&transition), 1.0).is_none());
        assert!(state.reconcile(Some(&transition), 0.5).is_none());
        assert!(state.reconcile(None, 0.5).is_none());
    }

    /// A scene that never has colors holds its transition for two seconds,
    /// and the transition then takes its full duration.
    #[test]
    fn a_transition_waits_a_bounded_time_for_colors() {
        let mut state = FrameState::default();
        let transition = plan(1);
        for _ in 0..8 {
            let frame = state
                .reconcile(Some(&transition), 0.25)
                .expect("a waiting transition is active");
            assert_eq!(frame.progress, 0.0);
        }
        for progress in [0.25, 0.5, 0.75] {
            let frame = state
                .reconcile(Some(&transition), 0.25)
                .expect("the transition should run without colors");
            assert_eq!(frame.progress, progress);
        }
        assert!(state.reconcile(Some(&transition), 0.25).is_none());
    }

    /// A transition that interrupts another goes on moving the zones the
    /// other had not finished with. One that follows a finished transition, or
    /// a cut, moves its own zones alone.
    #[test]
    fn an_interrupting_transition_takes_over_the_zones_left_moving() {
        let [theater, desk] = [ZoneId::new(), ZoneId::new()];
        let first = plan(1).with_scope(TransitionScope::zones([theater], false));
        let next = plan(2).with_scope(TransitionScope::zones([desk], false));
        let scope = |state: &mut FrameState| {
            let frame = state.reconcile(Some(&next), 0.25);
            frame.expect("the transition should run").scope
        };

        let mut state = running(&first);
        for _ in 0..2 {
            assert_eq!(
                scope(&mut state),
                TransitionScope::zones([theater, desk], false),
                "interrupting"
            );
        }

        let mut state = running(&first);
        assert!(state.reconcile(Some(&first), 1.0).is_none());
        assert_eq!(scope(&mut state), next.scope, "following");

        let mut state = running(&first);
        assert!(state.reconcile(None, 0.25).is_none());
        assert_eq!(scope(&mut state), next.scope, "after a cut");
    }

    /// Colors of the scene an interrupted transition led to say nothing of
    /// the next one's, and a cut waits for none.
    #[test]
    fn each_transition_waits_for_its_own_colors() {
        let mut state = running(&plan(1));
        let next = plan(2);
        for _ in 0..2 {
            let frame = state
                .reconcile(Some(&next), 0.25)
                .expect("the next transition should wait");
            assert_eq!(frame.progress, 0.0);
        }
        let cut = plan_with(3, SceneId::new(), SceneId::new(), 0, EasingFunction::Linear);
        assert!(state.reconcile(Some(&cut), 0.0).is_none());
    }
}
