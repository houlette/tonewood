//! Makes speech from the system's voice fit for a cue: at the session's rate,
//! without the silence around it, and as loud as every other word. Not for the
//! audio thread: it allocates, and takes its time.

use std::sync::Arc;

use crate::sample_rate::SampleRate;

/// The peak of every word. Chosen by judgment, not by ear.
const PEAK: f32 = 0.5;
/// What is quieter than this, of the word's peak, is silence around it.
const SILENCE: f32 = 0.01;
/// Kept before and after what is not silent.
const MARGIN_SECS: f64 = 0.005;
/// Zero crossings of the filter on each side.
const LOBES: f64 = 16.0;

/// `speech` at `from_hz`, ready to be a cue in a session at `to`. `None` if
/// there is nothing to hear in it.
pub fn cue_word(speech: &[f32], from_hz: u32, to: SampleRate) -> Option<Arc<[f32]>> {
    if from_hz == 0 || speech.iter().any(|x| !x.is_finite()) {
        return None;
    }
    let peak = speech.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    // Below -80 dBFS nobody spoke.
    if peak < 1e-4 {
        return None;
    }
    let loud = |x: &f32| x.abs() >= peak * SILENCE;
    let margin = (MARGIN_SECS * f64::from(from_hz)).ceil() as usize;
    let first = speech.iter().position(loud)?.saturating_sub(margin);
    let last = (speech.iter().rposition(loud)? + 1 + margin).min(speech.len());
    let word = speech.get(first..last)?;
    let gain = f64::from(PEAK / peak);

    let step = f64::from(from_hz) / to.as_f64();
    // Below half of the lower rate, in cycles per input frame times two.
    let cutoff = (1.0 / step).min(1.0) * 0.95;
    let reach = LOBES / cutoff;
    let frames = (word.len() as f64 / step).ceil() as usize;
    Some(
        (0..frames)
            .map(|n| {
                let at = n as f64 * step;
                let low = (at - reach).ceil().max(0.0) as usize;
                let high = ((at + reach).floor() as usize + 1).min(word.len());
                let near = word.iter().enumerate().take(high).skip(low);
                let sum: f64 = near
                    .map(|(i, &x)| {
                        let d = i as f64 - at;
                        let angle = std::f64::consts::PI * d * cutoff;
                        let sinc = if d == 0.0 { 1.0 } else { angle.sin() / angle };
                        let window = (std::f64::consts::FRAC_PI_2 * d / reach).cos().powi(2);
                        f64::from(x) * sinc * window
                    })
                    .sum();
                (sum * cutoff * gain) as f32
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: u32, frames: usize, level: f64) -> Vec<f32> {
        let step = std::f64::consts::TAU * hz / f64::from(rate);
        (0..frames)
            .map(|i| (level * (step * i as f64).sin()) as f32)
            .collect()
    }

    #[test]
    fn a_word_loses_its_silence_and_keeps_its_pitch() {
        // As the system's voices give it: 22.05 kHz, silence around it.
        let mut speech = vec![0.0_f32; 4_410];
        speech.extend(tone(440.0, 22_050, 11_025, 0.1));
        speech.extend([0.0; 2_205]);
        for to in [
            SampleRate::Hz44100,
            SampleRate::Hz48000,
            SampleRate::Hz96000,
        ] {
            let word = cue_word(&speech, 22_050, to).expect("a word");
            let rate = to.as_f64();
            let long = word.len() as f64 / rate;
            assert!((0.5..0.52).contains(&long), "{long} s at {to:?}");
            // The tone starts after the margin, and is as loud as asked.
            let start = 110.0 / 22_050.0;
            for (i, &x) in word.iter().enumerate() {
                let t = i as f64 / rate - start;
                if (0.01..0.49).contains(&t) {
                    let want = 0.5 * (std::f64::consts::TAU * 440.0 * t).sin();
                    assert!((f64::from(x) - want).abs() < 0.003, "{x} for {want}");
                }
            }
        }
    }

    #[test]
    fn what_does_not_fit_into_a_lower_rate_does_not_fold_back() {
        let mut speech = tone(1_000.0, 96_000, 9_600, 0.5);
        for (s, high) in speech.iter_mut().zip(tone(30_000.0, 96_000, 9_600, 0.5)) {
            *s += high;
        }
        let word = cue_word(&speech, 96_000, SampleRate::Hz44100).expect("a word");
        let peak = word[500..3_900].iter().fold(0.0_f32, |p, x| p.max(x.abs()));
        assert!((0.24..0.27).contains(&peak), "{peak}");
    }

    #[test]
    fn silence_and_nonsense_are_no_word() {
        let to = SampleRate::Hz48000;
        assert!(cue_word(&[], 22_050, to).is_none());
        assert!(cue_word(&[0.0; 100], 22_050, to).is_none());
        assert!(cue_word(&[0.1, f32::NAN], 22_050, to).is_none());
        assert!(cue_word(&[0.1; 10], 0, to).is_none());
    }
}
