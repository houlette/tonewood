//! Which note a sample without a name was recorded at.

use tonewood_dsp::{SampleRate, Tuner};

/// The tuner needs a moment, and the start of a note is sharp.
const FEWEST_READINGS: usize = 6;
/// This part of the readings has to agree, to within half a semitone.
const AGREE: f64 = 0.7;

/// The root of one channel of audio as a MIDI note with cents as its
/// fraction, or `None` if it does not hold one steady note. Works for notes
/// from about A0 to G6, as the tuner does, and can be an octave out if the
/// sample has hardly any fundamental.
pub fn root_pitch(audio: &[f32], rate_hz: u32) -> Option<f64> {
    // Far from the rates that the tuner knows, frames are added or joined.
    // What that does to the highs is far above the notes it hears.
    if (1..30_000).contains(&rate_hz) {
        let next = audio.iter().skip(1).chain(audio.last());
        let pairs = audio.iter().zip(next);
        let double: Vec<f32> = pairs.flat_map(|(a, b)| [*a, 0.5 * (a + b)]).collect();
        return root_pitch(&double, 2 * rate_hz);
    }
    if rate_hz > 120_000 {
        let half: Vec<f32> = audio.chunks_exact(2).map(|x| 0.5 * (x[0] + x[1])).collect();
        return root_pitch(&half, rate_hz / 2);
    }
    // At a rate nearby the tuner hears the audio at the wrong speed, which is
    // easily put right.
    let rate = SampleRate::ALL
        .into_iter()
        .min_by_key(|r| r.as_hz().abs_diff(rate_hz))?;
    let speed = f64::from(rate_hz) / rate.as_f64();
    let mut tuner = Tuner::new(rate);
    let mut notes = Vec::new();
    let mut analyses = 0;
    for block in audio.chunks(64) {
        if tuner.process(block) {
            analyses += 1;
            notes.extend(
                tuner
                    .reading()
                    .map(|r| 69.0 + 12.0 * (r.hz * speed / 440.0).log2()),
            );
        }
    }
    notes.sort_by(f64::total_cmp);
    let middle = *notes.get(notes.len() / 2)?;
    let agree = notes.iter().filter(|n| (*n - middle).abs() < 0.5).count();
    // A clang that sounds like a note for an instant is not one.
    let steady = agree as f64 >= AGREE * notes.len() as f64 && notes.len() * 3 >= analyses;
    (notes.len() >= FEWEST_READINGS && steady).then_some(middle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_notes_at_any_rate_and_not_noise() {
        for rate in [8_000_u32, 22_050, 32_000, 44_100, 96_000, 192_000] {
            for note in [28.0, 45.2, 60.0, 81.0] {
                let hz = 440.0 * ((note - 69.0) / 12.0_f64).exp2();
                let audio: Vec<f32> = (0..rate)
                    .map(|i| {
                        let t = f64::from(i) / f64::from(rate);
                        let turn = std::f64::consts::TAU * hz * t;
                        ((-2.0 * t).exp() * 0.3 * (turn.sin() + 0.5 * (2.0 * turn).sin())) as f32
                    })
                    .collect();
                let heard = root_pitch(&audio, rate).expect("a note");
                assert!((heard - note).abs() < 0.02, "{note} at {rate}: {heard}");
            }
        }
        let mut state = 1_u32;
        let noise: Vec<f32> = (0..48_000)
            .map(|i| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 16) as f32 / 65_536.0 * (-(i as f32) / 6_000.0).exp() - 0.5
            })
            .collect();
        assert_eq!(root_pitch(&noise, 48_000), None);
        assert_eq!(root_pitch(&[], 48_000), None);
    }
}
