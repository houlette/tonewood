//! Gets the recording of an impulse response into shape: checked, at the right
//! sample rate, and not too long. Not for the audio thread.

use std::f64::consts::PI;

use crate::resample::resample;
use crate::SampleRate;

/// How long a response may be. A longer one fades out up to there.
pub(crate) struct Longest {
    pub secs: f64,
    pub fade_out_secs: f64,
}

pub(crate) struct Impulse {
    /// Equally long, and without silence at the end.
    pub sides: Vec<Vec<f32>>,
    pub frames: usize,
    pub cut_off: bool,
    /// Where it is loudest.
    pub peak_frame: usize,
}

impl Impulse {
    /// `None` if the channels are not equally long, or some of the recording
    /// is not a number.
    pub fn new(
        channels: &[Vec<f32>],
        recorded_at: SampleRate,
        rate: SampleRate,
        longest: &Longest,
    ) -> Option<Self> {
        let long = channels.first()?.len();
        let sound = |c: &Vec<f32>| c.len() == long && c.iter().all(|x| x.is_finite());
        if !channels.iter().all(sound) {
            return None;
        }

        // More than is kept, so that converting the end has all it needs.
        let kept = long.min(((longest.secs + 0.1) * recorded_at.as_f64()) as usize);
        let mut sides: Vec<Vec<f32>> = channels
            .iter()
            .map(|c| resample(&c[..kept], recorded_at, rate))
            .collect();
        let most = (longest.secs * rate.as_f64()) as usize;
        let last = |c: &Vec<f32>| c.iter().rposition(|x| *x != 0.0).map_or(0, |i| i + 1);
        let sounding = sides.iter().map(last).max().unwrap_or(0);
        let frames = sounding.min(most);
        let cut_off = sounding > most;
        let fade = (longest.fade_out_secs * rate.as_f64()) as usize;
        for side in &mut sides {
            side.truncate(frames);
            if cut_off {
                for (i, x) in side.iter_mut().rev().take(fade).enumerate() {
                    *x *= (0.5 - 0.5 * (PI * (i + 1) as f64 / fade as f64).cos()) as f32;
                }
            }
        }
        let height = |i: usize| sides.iter().fold(0.0_f32, |p, s| p.max(s[i].abs()));
        let peak_frame = (0..frames)
            .rev()
            .max_by(|&a, &b| height(a).total_cmp(&height(b)))
            .unwrap_or(0);
        Some(Self {
            sides,
            frames,
            cut_off,
            peak_frame,
        })
    }
}
