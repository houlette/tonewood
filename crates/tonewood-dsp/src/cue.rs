//! Headphone cue balance law ("More Me <-> More Band", Spec Section 2.3).

use rtsan_standalone::nonblocking;

/// `(me_gain, band_gain)` for a `tilt` in `-1..=1`, where `-1` is all "Me",
/// `0` is both at unity and `1` is all "Band".
///
/// Moving towards one side only attenuates the other (linearly in amplitude),
/// so the control can never make the cue louder than at centre. A non-finite
/// tilt is treated as centre.
#[inline]
#[nonblocking]
pub fn tilt_gains(tilt: f32) -> (f32, f32) {
    let t = if tilt.is_finite() {
        tilt.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    ((1.0 - t).min(1.0), (1.0 + t).min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centre_is_unity_ends_mute_and_nothing_boosts() {
        assert_eq!(tilt_gains(0.0), (1.0, 1.0));
        assert_eq!(tilt_gains(-1.0), (1.0, 0.0));
        assert_eq!(tilt_gains(1.0), (0.0, 1.0));
        assert_eq!(tilt_gains(0.5), (0.5, 1.0));
        assert_eq!(tilt_gains(-7.0), (1.0, 0.0));
        assert_eq!(tilt_gains(f32::NAN), (1.0, 1.0));
        for i in -100..=100 {
            let (me, band) = tilt_gains(i as f32 / 100.0);
            assert!((0.0..=1.0).contains(&me) && (0.0..=1.0).contains(&band));
        }
    }
}
