//! The gain laws of the song file's mix values (`docs/SONGPROJ_FORMAT.md`),
//! and the transport's fades.

use rtsan_standalone::nonblocking;

use crate::plan::STRIP;

/// A level or gain in hundredths of a dB as a linear factor; 0 is exactly 1.
pub fn gain_from_centi_db(centi_db: i32) -> f32 {
    10.0_f64.powf(f64::from(centi_db) / 2000.0) as f32
}

/// A part's level. The bottom of its range is silence.
pub fn level_gain(centi_db: i32) -> f32 {
    level(f64::from(centi_db))
}

/// [`level_gain`] on the way between two settings.
#[inline]
#[nonblocking]
pub(crate) fn level(centi_db: f64) -> f32 {
    if centi_db <= -12_000.0 {
        0.0
    } else {
        10.0_f64.powf(centi_db / 2000.0) as f32
    }
}

/// A lane's blend: 500 is unity and the law is linear, so a pair set to `a`
/// and `1000 - a` always adds up to the same gain.
pub fn blend_gain(blend: i32) -> f32 {
    blend as f32 / 500.0
}

/// [`blend_gain`] on the way between two settings.
#[inline]
#[nonblocking]
pub(crate) fn blend_at(blend: f64) -> f32 {
    (blend / 500.0) as f32
}

/// Left and right gain of a part's pan, `-1000..=1000`: constant power,
/// exactly 1 at the centre and +3 dB on the near side at either end.
pub fn pan_gains(pan: i32) -> [f32; 2] {
    pan_sides(f64::from(pan))
}

/// [`pan_gains`] on the way between two settings.
#[inline]
#[nonblocking]
pub(crate) fn pan_sides(pan: f64) -> [f32; 2] {
    let p = pan / 1000.0;
    [(1.0 - p).sqrt() as f32, (1.0 + p).sqrt() as f32]
}

/// How far other voices step back while one of a stack is recorded, in
/// hundredths of a dB. By judgment.
pub const STEP_BACK_CENTI_DB: i32 = -900;

/// A part's direct sound and what it sends to the studio room, for its
/// distance, `0..=1000`. Close up is exactly the direct sound alone. Moving
/// back takes up to 9 dB off it, evenly in dB, as the room comes up linearly.
pub fn distance_gains(distance: i32) -> [f32; 2] {
    direct_and_send(f64::from(distance))
}

/// [`distance_gains`] on the way between two settings.
#[inline]
#[nonblocking]
pub(crate) fn direct_and_send(distance: f64) -> [f32; 2] {
    let x = distance / 1000.0;
    [10.0_f64.powf(-9.0 * x / 20.0) as f32, x as f32]
}

/// A part's gains together: left and right of its direct sound, then of what
/// it sends to the room.
#[inline]
#[nonblocking]
pub(crate) fn strip_gains(level: f32, pan: [f32; 2], [direct, send]: [f32; 2]) -> [f32; STRIP] {
    let [left, right] = pan.map(|g| level * g);
    [left * direct, right * direct, left * send, right * send]
}

/// The equal-power fade-in at `x` from 0 to 1. A fade-out is the same curve at
/// `1 - x`, so the squares of a crossfade's two gains add up to 1. Only
/// `+ - * /` and `sqrt`, which give the same bits on every platform.
pub fn fade_gain(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    (x * x * (3.0 - 2.0 * x)).sqrt()
}

/// How long playback takes to fade in or out on play, stop and locate.
pub const FADE_MS: f64 = 10.0;

/// The gain `level` frames into a transport fade of `fade` frames. Level at
/// both ends, so neither end has a corner; the steepest step is `1.5 / fade`.
#[inline]
#[nonblocking]
pub(crate) fn transport_gain(level: usize, fade: usize) -> f32 {
    if level >= fade {
        return 1.0;
    }
    let x = level as f64 / fade as f64;
    (x * x * (3.0 - 2.0 * x)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_values_are_exactly_unity_and_the_ends_are_as_documented() {
        assert_eq!(gain_from_centi_db(0), 1.0);
        assert_eq!(level_gain(0), 1.0);
        assert_eq!(level_gain(-12_000), 0.0);
        assert!(level_gain(-11_999) > 0.0);
        assert_eq!(blend_gain(500), 1.0);
        assert_eq!(blend_gain(0), 0.0);
        assert_eq!(blend_gain(1000), 2.0);
        assert_eq!(pan_gains(0), [1.0, 1.0]);
        assert_eq!(distance_gains(0), [1.0, 0.0]);
        assert_eq!(distance_gains(1000), [gain_from_centi_db(-900), 1.0]);
        assert_eq!(pan_gains(-1000), [std::f32::consts::SQRT_2, 0.0]);
        assert_eq!(pan_gains(1000), [0.0, std::f32::consts::SQRT_2]);
    }

    #[test]
    fn moving_back_is_steadily_less_direct_and_more_room() {
        for d in 1..=1000 {
            let (near, far) = (distance_gains(d - 1), distance_gains(d));
            assert!(far[0] < near[0] && far[1] > near[1], "{d}");
        }
    }

    #[test]
    fn pans_and_crossfades_keep_constant_power() {
        for pan in -1000..=1000 {
            let [l, r] = pan_gains(pan);
            assert!((l * l + r * r - 2.0).abs() < 1e-6, "{pan}");
        }
        for i in 0..=1000 {
            let x = f64::from(i) / 1000.0;
            let power = fade_gain(x).powi(2) + fade_gain(1.0 - x).powi(2);
            assert!((power - 1.0).abs() < 1e-12, "{x}: {power}");
        }
        assert_eq!(fade_gain(0.0), 0.0);
        assert_eq!(fade_gain(1.0), 1.0);
    }
}
