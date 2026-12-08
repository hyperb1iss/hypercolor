use std::sync::Arc;

use hypercolor_core::scene::transition::ZoneFade;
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
///
/// The plan lists every zone whose last change of hands was a fade. The clock
/// knows which of those fades it has seen and which are over, so between them
/// they say what is moving now.
#[derive(Debug, Clone, Default)]
pub(crate) struct FrameState {
    transition_identity: Option<TransitionIdentity>,
    /// The epoch of the newest plan this has read, and that plan's fades.
    seen_epoch: u64,
    seen_fades: Option<Arc<[ZoneFade]>>,
    /// What the transition moves: the zones the plan hands over, and those an
    /// earlier transition had not finished with. Nothing that was cut.
    scope: TransitionScope,
    transition_progress: f32,
    wait_left_secs: f32,
    has_colors: bool,
}

impl FrameState {
    pub(crate) fn reconcile(
        &mut self,
        plan: Option<&TransitionPlan>,
        delta_secs: f32,
    ) -> Option<TransitionFrame> {
        let Some(plan) = plan else {
            self.transition_identity = None;
            self.seen_fades = None;
            self.transition_progress = 0.0;
            return None;
        };

        let identity = plan.identity();
        let starts = self.transition_identity != Some(identity);
        let same_fades = self
            .seen_fades
            .as_ref()
            .is_some_and(|fades| Arc::ptr_eq(fades, &plan.fades));
        if starts || !same_fades {
            self.scope = self.scope_under(plan, starts);
            self.seen_epoch = plan.epoch;
            self.seen_fades = Some(Arc::clone(&plan.fades));
        }
        if starts {
            self.transition_identity = Some(identity);
            self.transition_progress = 0.0;
            self.wait_left_secs = INCOMING_COLORS_WAIT_SECS;
            self.has_colors = false;
        }

        if self.scope.is_empty() || plan.spec.duration_ms == 0 {
            self.transition_progress = 1.0;
        } else if !self.has_colors && self.wait_left_secs > 0.0 {
            // The first frame's delta is the time before the switch.
            if !starts {
                self.wait_left_secs -= delta_secs;
            }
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

    /// The fades of `plan` that are new to this clock, and the ones it has not
    /// finished. A fade it finished stays in the list until its zone changes
    /// hands, and is not started over.
    fn scope_under(&self, plan: &TransitionPlan, starts: bool) -> TransitionScope {
        let running = self.transition_identity.is_some() && self.transition_progress < 1.0;
        // A new plan whose epoch is not newer is of another scene manager.
        let restarted = starts && plan.epoch <= self.seen_epoch;
        TransitionScope::of_fades(plan.fades.iter().filter(|fade| {
            restarted || fade.epoch > self.seen_epoch || (running && self.scope.includes(fade.zone))
        }))
    }

    /// The transition that is over and what it was moving when it arrived.
    /// What was cut out of it on the way is not part of that.
    pub(crate) fn arrived(&self) -> Option<(TransitionIdentity, &TransitionScope)> {
        let identity = self.transition_identity?;
        (self.transition_progress >= 1.0).then_some((identity, &self.scope))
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
    use hypercolor_core::scene::transition::ZoneFade;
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
            [fade(ZoneId::new(), epoch)],
        )
    }

    fn fade(zone: ZoneId, epoch: u64) -> ZoneFade {
        ZoneFade {
            zone,
            owner: SceneId::DEFAULT,
            epoch,
            primary: false,
        }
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
    /// and the transition then takes its full duration. The seconds count from
    /// the switch, however long ago the frame before it was.
    #[test]
    fn a_transition_waits_a_bounded_time_for_colors() {
        let mut state = FrameState::default();
        let transition = plan(1);
        for delta_secs in [5.0].into_iter().chain([0.25; 8]) {
            let frame = state
                .reconcile(Some(&transition), delta_secs)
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

    /// A plan lists the standing fades of the plans before it. A clock moves
    /// the ones it had not finished along with the plan's own, and those of a
    /// plan that came and went between two frames. It starts none over.
    #[test]
    fn a_transition_moves_every_fade_that_is_not_over() {
        let [theater, desk] = [ZoneId::new(), ZoneId::new()];
        let with = |plan: TransitionPlan, fades: &[ZoneFade]| TransitionPlan {
            fades: fades.into(),
            ..plan
        };
        let first = with(plan(1), &[fade(theater, 1)]);
        let next = with(plan(2), &[fade(theater, 1), fade(desk, 2)]);
        let scope = |state: &mut FrameState, plan: &TransitionPlan| {
            let frame = state.reconcile(Some(plan), 0.25);
            frame.expect("the transition should run").scope
        };
        let only = |zone| TransitionScope::zones([zone], false);
        let both = TransitionScope::zones([theater, desk], false);

        let mut state = running(&first);
        for _ in 0..2 {
            assert_eq!(scope(&mut state, &next), both, "interrupting");
        }

        let mut state = running(&first);
        assert!(state.reconcile(Some(&first), 1.0).is_none());
        for _ in 0..2 {
            assert_eq!(scope(&mut state, &next), only(desk), "following");
        }

        let mut state = FrameState::default();
        assert_eq!(scope(&mut state, &next), both, "the first was never seen");

        let mut state = running(&first);
        assert!(state.reconcile(None, 0.25).is_none());
        let alone = with(plan(2), &[fade(desk, 2)]);
        assert_eq!(scope(&mut state, &alone), only(desk), "after a cut");
    }

    /// A zone that is cut leaves the transition on the next frame, whichever
    /// plan brought it. The clock goes on for the others and is done when
    /// none is left.
    #[test]
    fn a_cut_zone_leaves_the_transition_and_the_clock_goes_on() {
        let [theater, desk] = [ZoneId::new(), ZoneId::new()];
        let fades = [fade(theater, 1), fade(desk, 2)];
        for cut in [theater, desk] {
            let next = TransitionPlan {
                fades: fades.into(),
                ..plan(2)
            };
            let mut state = running(&next);
            assert!(state.reconcile(Some(&next), 0.25).is_some());
            let rest = next.standing(|fade| fade.zone != cut).expect("the other");
            let frame = state.reconcile(Some(&rest), 0.25).expect("half way");
            assert_eq!(frame.progress, 0.5);
            assert_eq!(frame.scope, TransitionScope::of_fades(rest.fades.iter()));
            assert!(state.arrived().is_none());

            // A fade that was over long before is all the plan has left.
            let over = TransitionPlan {
                fades: [fade(ZoneId::new(), 1)].into(),
                ..rest
            };
            assert!(state.reconcile(Some(&over), 0.25).is_none());
            let (_, arrived) = state.arrived().expect("the transition is over");
            assert!(arrived.is_empty(), "and everything in it was cut");
        }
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
