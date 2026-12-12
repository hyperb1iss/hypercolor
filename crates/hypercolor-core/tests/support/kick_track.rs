/// The pad keeps the noise gate open between decaying 60 Hz kicks at 120 BPM.
pub fn kick_track(sample_rate: u32, beats: usize) -> Vec<f32> {
    let frames_per_beat = sample_rate as usize / 2;
    (0..frames_per_beat * beats)
        .map(|index| {
            let t = index as f64 / f64::from(sample_rate);
            let kick_time = (index % frames_per_beat) as f64 / f64::from(sample_rate);
            let pad = 0.08 * (std::f64::consts::TAU * 375.0 * t).sin();
            let kick =
                0.7 * (-20.0 * kick_time).exp() * (std::f64::consts::TAU * 60.0 * kick_time).sin();
            (pad + kick) as f32
        })
        .collect()
}
