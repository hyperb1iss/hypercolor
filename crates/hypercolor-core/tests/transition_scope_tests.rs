//! The part of the rig a transition plan moves.

use std::sync::Arc;

use hypercolor_core::scene::transition::ZoneFade;
use hypercolor_core::scene::{TransitionPlan, TransitionScope};
use hypercolor_types::scene::{
    ColorInterpolation, EasingFunction, SceneId, TransitionSpec, ZoneId,
};

fn fade(zone: ZoneId, epoch: u64, primary: bool) -> ZoneFade {
    ZoneFade {
        zone,
        owner: SceneId::new(),
        epoch,
        primary,
    }
}

#[test]
fn a_plan_tells_its_own_fades_from_the_ones_before_it() {
    let [theater, desk] = [ZoneId::new(), ZoneId::new()];
    let spec = TransitionSpec {
        duration_ms: 1_000,
        easing: EasingFunction::Linear,
        color_interpolation: ColorInterpolation::Oklab,
    };
    let fades = [fade(desk, 1, true), fade(theater, 2, false)];
    let plan = TransitionPlan::new(2, SceneId::new(), SceneId::new(), spec, fades);
    assert_eq!(plan.scope(), TransitionScope::zones([theater], false));
    assert_eq!(
        TransitionScope::of_fades(plan.fades.iter()),
        TransitionScope::zones([desk, theater], true),
        "the rig goes with the primary zone"
    );

    let list = Arc::clone(&plan.fades);
    let plan = plan.standing(|_| true).expect("every fade stands");
    assert!(
        Arc::ptr_eq(&list, &plan.fades),
        "a reader can tell that nothing was cut"
    );
    let plan = plan
        .standing(|fade| fade.zone == desk)
        .expect("the desk still fades");
    assert!(plan.scope().is_empty());
    assert_eq!(*plan.fades, fades[..1]);
    assert!(plan.standing(|_| false).is_none());
}
