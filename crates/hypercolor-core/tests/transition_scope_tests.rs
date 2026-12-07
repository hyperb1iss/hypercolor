//! The part of the rig a transition plan moves.

use hypercolor_core::scene::{TransitionPlan, TransitionScope};
use hypercolor_types::scene::{
    ColorInterpolation, EasingFunction, SceneId, TransitionSpec, ZoneId,
};

fn plan() -> TransitionPlan {
    TransitionPlan::new(
        1,
        SceneId::new(),
        SceneId::new(),
        TransitionSpec {
            duration_ms: 1_000,
            easing: EasingFunction::Linear,
            color_interpolation: ColorInterpolation::Oklab,
        },
    )
}

#[test]
fn a_plan_moves_the_whole_rig_unless_it_is_given_a_scope() {
    let [theater, desk] = [ZoneId::new(), ZoneId::new()];
    assert!(plan().scope.includes(desk) && plan().scope.includes_rig());

    let scoped = plan().with_scope(TransitionScope::zones([theater], false));
    assert_eq!(scoped.spec.duration_ms, plan().spec.duration_ms);
    assert!(scoped.scope.includes(theater) && !scoped.scope.includes(desk));
    assert!(!scoped.scope.includes_rig());
}

#[test]
fn a_union_holds_what_either_scope_does() {
    let [theater, hall] = [ZoneId::new(), ZoneId::new()];
    let scope = TransitionScope::zones([theater, theater], false);
    assert_eq!(
        scope.union(&TransitionScope::zones([hall], true)),
        TransitionScope::zones([hall, theater], true)
    );
    assert_eq!(
        scope.union(&scope),
        TransitionScope::zones([theater], false)
    );
    for (left, right) in [
        (&scope, &TransitionScope::WholeRig),
        (&TransitionScope::WholeRig, &scope),
    ] {
        assert_eq!(left.union(right), TransitionScope::WholeRig);
    }
}
