//! What the effects of a song can be set to: the names, units and ranges of
//! `docs/SONGPROJ_FORMAT.md`.
//!
//! One table per kind drives everything that need not know what a setting does:
//! validation, editing, listing, and what is handed to the audio side
//! ([`Effect::values`]). To add a kind, add it to [`EffectKind`] with its table
//! here, and have `tonewood-playback` build its processor from the values.

use serde_json::Value;

use crate::model::Effect;
use crate::settings::{self, choice, number, switch};
pub use crate::settings::{Param, Range, Settings};

/// The most effects on one lane, or on one part.
pub const MAX_EFFECTS: usize = 16;

/// The most values any kind has; see [`Effect::values`].
pub const MAX_EFFECT_VALUES: usize = EQ_BANDS * EQ_BAND.len();

const EQ_BANDS: usize = tonewood_dsp::MAX_EQ_BANDS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EffectKind {
    Eq,
    Compressor,
    DeEsser,
    Saturation,
    Delay,
    Reverb,
    DrumGate,
    TransientShaper,
    Amp,
    Chorus,
    Phaser,
    Tremolo,
    Gain,
}

const EQ_BAND: &[Param] = &[
    switch("on", false),
    choice(
        "shape",
        &[
            "bell",
            "low_shelf",
            "high_shelf",
            "tilt",
            "notch",
            "low_cut",
            "high_cut",
        ],
        0,
    ),
    number("slope_db_per_octave", 12, 96, 12),
    choice("placement", &["stereo", "mid", "side"], 0),
    number("frequency_centi_hz", 1_000, 2_000_000, 100_000),
    number("gain_centi_db", -3_000, 3_000, 0),
    number("q", 100, 40_000, 707),
    // Dynamics: none while the range is 0.
    number("range_centi_db", -3_000, 3_000, 0),
    number("threshold_centi_db", -9_000, 1_200, 0),
    number("ratio", 1_000, 100_000, 2_000),
    number("attack_us", 100, 1_000_000, 10_000),
    number("release_us", 1_000, 5_000_000, 100_000),
];

const COMPRESSOR: &[Param] = &[
    choice("character", &["vca", "fet", "opto", "bus_glue"], 0),
    number("threshold_centi_db", -6_000, 0, -2_000),
    number("ratio", 1_000, 100_000, 4_000),
    number("attack_us", 20, 300_000, 5_000),
    number("release_us", 5_000, 3_000_000, 100_000),
    number("makeup_centi_db", -2_400, 2_400, 0),
    number("key_low_cut_centi_hz", 1_000, 50_000, 1_000),
];

const DE_ESSER: &[Param] = &[
    number("frequency_centi_hz", 200_000, 1_200_000, 500_000),
    number("threshold_centi_db", -4_000, 0, -800),
    number("most_centi_db", 0, 2_400, 800),
];

const SATURATION: &[Param] = &[
    choice("character", &["tape", "tube"], 0),
    number("drive_centi_db", 0, 2_400, 600),
    number("output_centi_db", -2_400, 2_400, 0),
];

const DELAY: &[Param] = &[
    choice(
        "note",
        &["free", "half", "quarter", "eighth", "sixteenth"],
        3,
    ),
    choice("feel", &["straight", "dotted", "triplet"], 1),
    // Used by `free` only.
    number("time_us", 1_000, 2_000_000, 500_000),
    number("feedback", 0, 950, 350),
    number("low_cut_centi_hz", 2_000, 100_000, 15_000),
    number("high_cut_centi_hz", 100_000, 1_600_000, 500_000),
    switch("ping_pong", false),
    number("duck_centi_db", 0, 2_400, 900),
    number("duck_threshold_centi_db", -6_000, 0, -3_600),
    number("duck_release_us", 20_000, 2_000_000, 250_000),
];

const REVERB: &[Param] = &[
    choice("space", &["room", "plate", "hall", "spring"], 1),
    number("decay_ms", 200, 10_000, 1_800),
    number("predelay_us", 0, 200_000, 10_000),
    number("damping_centi_hz", 100_000, 1_600_000, 600_000),
    number("low_cut_centi_hz", 2_000, 100_000, 15_000),
];

const DRUM_GATE: &[Param] = &[
    number("threshold_centi_db", -8_000, 0, -3_000),
    number("hysteresis_centi_db", 0, 2_400, 600),
    number("ratio", 1_000, 100_000, 100_000),
    number("most_centi_db", 0, 9_000, 4_000),
    number("attack_us", 20, 100_000, 100),
    number("hold_us", 0, 2_000_000, 50_000),
    number("release_us", 5_000, 3_000_000, 100_000),
    number("key_low_cut_centi_hz", 1_000, 1_000_000, 1_000),
    number("key_high_cut_centi_hz", 10_000, 2_000_000, 2_000_000),
];

const TRANSIENT_SHAPER: &[Param] = &[
    number("attack_centi_db", -2_400, 2_400, 0),
    number("sustain_centi_db", -2_400, 2_400, 0),
    number("attack_us", 1_000, 200_000, 20_000),
    number("sustain_us", 20_000, 3_000_000, 300_000),
    number("output_centi_db", -2_400, 2_400, 0),
];

const AMP: &[Param] = &[
    choice("character", &["clean", "crunch", "lead", "bass"], 0),
    number("gain", 0, 10_000, 4_000),
    number("bass_centi_db", -1_200, 1_200, 0),
    number("mid_centi_db", -1_200, 1_200, 0),
    number("treble_centi_db", -1_200, 1_200, 0),
    number("output_centi_db", -2_400, 2_400, 0),
];

// How often a wave comes round: once in a note, or so often in a second.
const WAVE_NOTE: Param = choice(
    "note",
    &["free", "half", "quarter", "eighth", "sixteenth"],
    0,
);
const WAVE_FEEL: Param = choice("feel", &["straight", "dotted", "triplet"], 0);
/// Used by `free` only.
const fn wave_rate(default: i32) -> Param {
    number("rate_milli_hz", 50, 12_000, default)
}

// The first five are the same for all three, in the same places.
const CHORUS: &[Param] = &[
    WAVE_NOTE,
    WAVE_FEEL,
    wave_rate(600),
    number("depth", 0, 1_000, 500),
    number("width", 0, 1_000, 500),
];

const PHASER: &[Param] = &[
    WAVE_NOTE,
    WAVE_FEEL,
    wave_rate(400),
    number("depth", 0, 1_000, 600),
    number("width", 0, 1_000, 0),
    number("feedback", 0, 900, 300),
];

const TREMOLO: &[Param] = &[
    WAVE_NOTE,
    WAVE_FEEL,
    wave_rate(5_000),
    number("depth", 0, 1_000, 500),
    number("width", 0, 1_000, 0),
    number("shape", 0, 1_000, 0),
];

const GAIN: &[Param] = &[
    number("gain_centi_db", -6_000, 2_400, 0),
    number("trim_left_centi_db", -1_200, 1_200, 0),
    number("trim_right_centi_db", -1_200, 1_200, 0),
    switch("invert_left", false),
    switch("invert_right", false),
];

impl EffectKind {
    pub const ALL: [Self; 13] = [
        Self::Eq,
        Self::Compressor,
        Self::DeEsser,
        Self::Saturation,
        Self::Delay,
        Self::Reverb,
        Self::DrumGate,
        Self::TransientShaper,
        Self::Amp,
        Self::Chorus,
        Self::Phaser,
        Self::Tremolo,
        Self::Gain,
    ];

    /// As in song files.
    pub fn name(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Compressor => "compressor",
            Self::DeEsser => "de_esser",
            Self::Saturation => "saturation",
            Self::Delay => "delay",
            Self::Reverb => "reverb",
            Self::DrumGate => "drum_gate",
            Self::TransientShaper => "transient_shaper",
            Self::Amp => "amp",
            Self::Chorus => "chorus",
            Self::Phaser => "phaser",
            Self::Tremolo => "tremolo",
            Self::Gain => "gain",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    /// Its settings, or those of each of its [`Self::bands`] if it has any.
    pub fn params(self) -> &'static [Param] {
        match self {
            Self::Eq => EQ_BAND,
            Self::Compressor => COMPRESSOR,
            Self::DeEsser => DE_ESSER,
            Self::Saturation => SATURATION,
            Self::Delay => DELAY,
            Self::Reverb => REVERB,
            Self::DrumGate => DRUM_GATE,
            Self::TransientShaper => TRANSIENT_SHAPER,
            Self::Amp => AMP,
            Self::Chorus => CHORUS,
            Self::Phaser => PHASER,
            Self::Tremolo => TREMOLO,
            Self::Gain => GAIN,
        }
    }

    /// The most bands it can have; 0 for one that has none.
    pub fn bands(self) -> usize {
        match self {
            Self::Eq => EQ_BANDS,
            _ => 0,
        }
    }

    /// How much of it there is at first, in thousandths.
    pub fn starting_blend(self) -> i32 {
        match self {
            Self::Delay | Self::Reverb => 250,
            Self::Chorus => 400,
            _ => 1000,
        }
    }

    /// Every setting of a new one (or of a new band), with those `given`. The
    /// characters of a compressor and the spaces of a reverb differ in what
    /// the others start from.
    pub fn starting_settings(self, given: &Settings) -> Settings {
        let picked = |name| given.get(name).and_then(Value::as_str);
        let own: &[(&str, i32)] = match (self, picked("character").or(picked("space"))) {
            (Self::Compressor, Some("fet")) => &[("attack_us", 200), ("release_us", 60_000)],
            (Self::Compressor, Some("opto")) => &[
                ("ratio", 3_000),
                ("attack_us", 10_000),
                ("release_us", 60_000),
            ],
            (Self::Compressor, Some("bus_glue")) => &[("ratio", 2_000), ("attack_us", 10_000)],
            (Self::Reverb, Some("room")) => &[
                ("decay_ms", 600),
                ("predelay_us", 0),
                ("damping_centi_hz", 500_000),
                ("low_cut_centi_hz", 10_000),
            ],
            (Self::Reverb, Some("hall")) => &[
                ("decay_ms", 2_600),
                ("predelay_us", 20_000),
                ("damping_centi_hz", 400_000),
                ("low_cut_centi_hz", 12_000),
            ],
            (Self::Reverb, Some("spring")) => &[
                ("decay_ms", 2_200),
                ("predelay_us", 0),
                ("damping_centi_hz", 300_000),
                ("low_cut_centi_hz", 12_000),
            ],
            _ => &[],
        };
        let defaults = self.params().iter().map(|p| {
            let value = own.iter().find(|(name, _)| *name == p.name);
            let value = value.map_or_else(|| p.default_value(), |&(_, n)| n.into());
            (p.name.to_string(), value)
        });
        let given = given.iter().map(|(k, v)| (k.clone(), v.clone()));
        defaults.chain(given).collect()
    }

    /// Refuses a setting this version does not have, or does not allow.
    pub(crate) fn check_new(self, settings: &Settings) -> Result<(), String> {
        settings::check_new(self.name(), self.params(), settings)
    }
}

impl Effect {
    /// The kind, or the name of one this version does not know.
    pub fn known_kind(&self) -> Result<EffectKind, &str> {
        EffectKind::from_name(&self.kind).ok_or(&self.kind)
    }

    /// Its settings, or those of each band.
    fn groups(&self, kind: EffectKind) -> &[Settings] {
        if kind.bands() > 0 {
            &self.bands
        } else {
            std::slice::from_ref(&self.settings)
        }
    }

    /// Every setting as a number, in the order of [`EffectKind::params`], band
    /// after band: a choice by its place in the list and a switch as 0 or 1.
    /// What is not there, or not known, is the default. Meant for a processor
    /// on the audio thread. `None` for a kind this version does not know.
    pub fn values(&self) -> Option<[i32; MAX_EFFECT_VALUES]> {
        let kind = self.known_kind().ok()?;
        let params = kind.params();
        let mut out = [0; MAX_EFFECT_VALUES];
        for (group, out) in (0..kind.bands().max(1)).zip(out.chunks_exact_mut(params.len())) {
            let settings = self.groups(kind).get(group);
            for (param, out) in params.iter().zip(out) {
                *out = param.value_in(settings);
            }
        }
        Some(out)
    }

    /// Settings of a known kind that this version does not have, or cannot
    /// set to what they are set to, as `name` or `name = value`. They are kept,
    /// and played as the default.
    pub fn unknown_settings(&self) -> Vec<String> {
        let Ok(kind) = self.known_kind() else {
            return Vec::new();
        };
        let groups = self.groups(kind).iter();
        let mut out: Vec<String> = groups
            .flat_map(|group| settings::unknown(kind.params(), group))
            .collect();
        // Neither has a meaning where it does not belong.
        if kind.bands() > 0 {
            out.extend(self.settings.keys().cloned());
        } else if !self.bands.is_empty() {
            out.push("bands".to_string());
        }
        out.extend(self.extra.keys().cloned());
        out.sort();
        out.dedup();
        out
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        let Ok(kind) = self.known_kind() else {
            return Ok(());
        };
        if kind.bands() > 0 && self.bands.len() > kind.bands() {
            return Err(format!("{} has at most {} bands", self.kind, kind.bands()));
        }
        let mut groups = self.groups(kind).iter();
        groups.try_for_each(|group| settings::check(kind.params(), group))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonewood_dsp::*;

    #[test]
    fn every_table_fits_and_names_are_used_once() {
        for kind in EffectKind::ALL {
            let params = kind.params();
            assert!(params.len() * kind.bands().max(1) <= MAX_EFFECT_VALUES);
            assert_eq!(EffectKind::from_name(kind.name()), Some(kind));
            for (i, p) in params.iter().enumerate() {
                assert!(params[..i].iter().all(|q| q.name != p.name), "{}", p.name);
                assert_eq!(p.number(&p.default_value()), Some(p.default_number()));
            }
        }
    }

    /// The tables repeat the ranges of the processors, in whole numbers.
    #[test]
    fn ranges_are_those_of_the_processors() {
        use EffectKind::*;
        let centi = 100.0;
        for (kind, name, unit, range) in [
            (Eq, "frequency_centi_hz", centi, EQ_HZ),
            (Eq, "gain_centi_db", centi, EQ_GAIN_DB),
            (Eq, "range_centi_db", centi, EQ_GAIN_DB),
            (Eq, "q", 1e3, EQ_Q),
            (Compressor, "threshold_centi_db", centi, COMP_THRESHOLD_DB),
            (Compressor, "ratio", 1e3, COMP_RATIO),
            (Compressor, "attack_us", 1e3, COMP_ATTACK_MS),
            (Compressor, "release_us", 1e3, COMP_RELEASE_MS),
            (Compressor, "makeup_centi_db", centi, COMP_MAKEUP_DB),
            (
                Compressor,
                "key_low_cut_centi_hz",
                centi,
                COMP_KEY_LOW_CUT_HZ,
            ),
            (DeEsser, "frequency_centi_hz", centi, DE_ESS_HZ),
            (DeEsser, "threshold_centi_db", centi, DE_ESS_THRESHOLD_DB),
            (DeEsser, "most_centi_db", centi, DE_ESS_MOST_DB),
            (Saturation, "drive_centi_db", centi, SAT_DRIVE_DB),
            (Saturation, "output_centi_db", centi, SAT_OUTPUT_DB),
            (Delay, "time_us", 1e3, DELAY_MS),
            (Delay, "feedback", 1e3, DELAY_FEEDBACK),
            (Delay, "low_cut_centi_hz", centi, DELAY_LOW_CUT_HZ),
            (Delay, "high_cut_centi_hz", centi, DELAY_HIGH_CUT_HZ),
            (Delay, "duck_centi_db", centi, DELAY_DUCK_DB),
            (
                Delay,
                "duck_threshold_centi_db",
                centi,
                DELAY_DUCK_THRESHOLD_DB,
            ),
            (Delay, "duck_release_us", 1e3, DELAY_DUCK_RELEASE_MS),
            (Reverb, "decay_ms", 1e3, REVERB_DECAY_SECS),
            (Reverb, "predelay_us", 1e3, REVERB_PREDELAY_MS),
            (Reverb, "damping_centi_hz", centi, REVERB_DAMPING_HZ),
            (Reverb, "low_cut_centi_hz", centi, REVERB_LOW_CUT_HZ),
            (DrumGate, "threshold_centi_db", centi, GATE_THRESHOLD_DB),
            (DrumGate, "hysteresis_centi_db", centi, GATE_HYSTERESIS_DB),
            (DrumGate, "ratio", 1e3, GATE_RATIO),
            (DrumGate, "most_centi_db", centi, GATE_MOST_DB),
            (DrumGate, "attack_us", 1e3, GATE_ATTACK_MS),
            (DrumGate, "hold_us", 1e3, GATE_HOLD_MS),
            (DrumGate, "release_us", 1e3, GATE_RELEASE_MS),
            (DrumGate, "key_low_cut_centi_hz", centi, GATE_KEY_LOW_CUT_HZ),
            (
                DrumGate,
                "key_high_cut_centi_hz",
                centi,
                GATE_KEY_HIGH_CUT_HZ,
            ),
            (TransientShaper, "attack_centi_db", centi, SHAPER_ATTACK_DB),
            (
                TransientShaper,
                "sustain_centi_db",
                centi,
                SHAPER_SUSTAIN_DB,
            ),
            (TransientShaper, "attack_us", 1e3, SHAPER_ATTACK_MS),
            (TransientShaper, "sustain_us", 1e3, SHAPER_SUSTAIN_MS),
            (TransientShaper, "output_centi_db", centi, SHAPER_OUTPUT_DB),
            (Amp, "gain", 1e3, AMP_GAIN),
            (Amp, "bass_centi_db", centi, AMP_TONE_DB),
            (Amp, "mid_centi_db", centi, AMP_TONE_DB),
            (Amp, "treble_centi_db", centi, AMP_TONE_DB),
            (Amp, "output_centi_db", centi, AMP_OUTPUT_DB),
            (Chorus, "rate_milli_hz", 1e3, MOD_HZ),
            (Chorus, "depth", 1e3, MOD_DEPTH),
            (Chorus, "width", 1e3, MOD_WIDTH),
            (Phaser, "rate_milli_hz", 1e3, MOD_HZ),
            (Phaser, "depth", 1e3, MOD_DEPTH),
            (Phaser, "width", 1e3, MOD_WIDTH),
            (Phaser, "feedback", 1e3, MOD_FEEDBACK),
            (Tremolo, "rate_milli_hz", 1e3, MOD_HZ),
            (Tremolo, "depth", 1e3, MOD_DEPTH),
            (Tremolo, "width", 1e3, MOD_WIDTH),
            (Tremolo, "shape", 1e3, MOD_SHAPE),
            (Gain, "gain_centi_db", centi, GAIN_DB),
            (Gain, "trim_left_centi_db", centi, GAIN_TRIM_DB),
            (Gain, "trim_right_centi_db", centi, GAIN_TRIM_DB),
        ] {
            let Some(Range::Number(low, high, _)) = kind
                .params()
                .iter()
                .find(|p| p.name == name)
                .map(|p| p.range)
            else {
                panic!("{kind:?} {name}");
            };
            let want = range.map(|x| (x * unit).round() as i32);
            assert_eq!([low, high], want, "{kind:?} {name}");
        }
    }
}
