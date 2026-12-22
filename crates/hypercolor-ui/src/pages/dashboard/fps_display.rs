const TARGET_LOCK_FRACTION: f64 = 0.05;
const TARGET_LOCK_MIN_FPS: f64 = 1.0;

pub fn stabilize_fps_for_display(raw_fps: f64, target_fps: u32) -> f64 {
    if !raw_fps.is_finite() || raw_fps <= 0.0 {
        return 0.0;
    }

    if target_fps == 0 {
        return raw_fps;
    }

    let target = f64::from(target_fps);
    let tolerance = (target * TARGET_LOCK_FRACTION).max(TARGET_LOCK_MIN_FPS);
    if (raw_fps - target).abs() <= tolerance {
        target
    } else {
        raw_fps
    }
}

pub fn stabilize_fps_for_display_f32(raw_fps: f32, target_fps: u32) -> f32 {
    #[allow(clippy::cast_possible_truncation)]
    {
        stabilize_fps_for_display(f64::from(raw_fps), target_fps) as f32
    }
}

/// Advances an exponential moving average by one sample. The first sample
/// seeds the average.
pub fn ema_step(average: Option<f64>, sample: f64, alpha: f64) -> f64 {
    match average {
        None => sample,
        Some(average) => average + alpha * (sample - average),
    }
}

/// How long one frame may take at `target_fps`, in milliseconds. Before a
/// target is known this is a frame at 30 fps.
#[must_use]
pub fn frame_share_ms(target_fps: u32) -> f64 {
    1000.0 / f64::from(if target_fps > 0 { target_fps } else { 30 })
}

/// The performance panel in one sentence. `on_target` is `None` until the
/// first reading.
#[must_use]
pub const fn performance_note(on_target: Option<bool>) -> &'static str {
    match on_target {
        None => "Waiting for the first reading",
        Some(true) => "Keeping up",
        Some(false) => "Running behind",
    }
}
