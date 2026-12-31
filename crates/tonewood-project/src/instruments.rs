//! What the instruments of a song can be set to: the names, units and ranges
//! of `docs/SONGPROJ_FORMAT.md`, and what they mean to `tonewood-dsp`.
//!
//! As for effects, one table per kind drives validation, editing and listing.

use std::path::PathBuf;

use serde_json::Value;
use tonewood_dsp::{
    Manual, OrganSettings, Percussion, PianoKind, PianoSettings, RotarySpeed, SynthEnvelope,
    SynthFilter, SynthFilterKind, SynthLfo, SynthOscillator, SynthPreset, SynthSettings, SynthWave,
    Vibrato, MANUAL_KEYS, PEDAL_KEYS,
};

use crate::model::Instrument;
use crate::settings::{self, choice, drawbars, number, path, switch, Param, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum InstrumentKind {
    Organ,
    ElectricPiano,
    Synth,
    /// Plays a library of samples, which stays where it is on the disk.
    Sampler,
}

const LEVEL: Param = number("level_centi_db", -6_000, 1_200, 0);

const ORGAN: &[Param] = &[
    choice("manual", &["upper", "lower", "pedals"], 0),
    drawbars("upper", 9, 888_000_000),
    drawbars("lower", 9, 888_000_000),
    drawbars("pedals", 2, 80),
    switch("percussion", false),
    choice("percussion_harmonic", &["second", "third"], 0),
    switch("percussion_soft", false),
    switch("percussion_slow", false),
    choice("vibrato", &["off", "v1", "v2", "v3", "c1", "c2", "c3"], 0),
    number("click", 0, 1_000, 700),
    number("drive", 0, 1_000, 0),
    switch("rotary", true),
    choice("rotary_speed", &["slow", "fast", "brake"], 0),
    LEVEL,
];

const ELECTRIC_PIANO: &[Param] = &[
    choice("model", &["tine", "reed"], 0),
    number("bark", 0, 1_000, 500),
    number("bell", 0, 1_000, 500),
    number("tremolo", 0, 1_000, 0),
    number("tremolo_milli_hz", 50, 12_000, 5_000),
    switch("pan", true),
    LEVEL,
];

const SAMPLER: &[Param] = &[path("library"), path("library_root"), LEVEL];

const WAVES: &[&str] = &["analog", "pulse", "vocal", "glass"];

/// Starts as the preset "saw".
const SYNTH: &[Param] = &[
    choice("osc1_wave", WAVES, 0),
    number("osc1_position", 0, 1_000, 667),
    number("osc1_level", 0, 1_000, 700),
    number("osc1_semitones", -36, 36, 0),
    number("osc1_cents", -100, 100, 0),
    choice("osc2_wave", WAVES, 0),
    number("osc2_position", 0, 1_000, 667),
    number("osc2_level", 0, 1_000, 700),
    number("osc2_semitones", -36, 36, 0),
    number("osc2_cents", -100, 100, 7),
    number("unison_voices", 1, tonewood_dsp::MOST_UNISON as i32, 1),
    number("detune_cents", 0, 100, 12),
    number("width", 0, 1_000, 800),
    choice("filter", &["low_24", "low_12", "band", "high"], 0),
    number("cutoff_centi_hz", 2_000, 2_000_000, 400_000),
    number("resonance", 0, 1_000, 100),
    number("filter_envelope_centi_octaves", -1_000, 1_000, 0),
    number("filter_follow_keys", 0, 1_000, 500),
    number("filter_velocity_centi_octaves", 0, 500, 100),
    number("filter_attack_us", 1_000, 20_000_000, 2_000),
    number("filter_decay_us", 5_000, 60_000_000, 800_000),
    number("filter_sustain", 0, 1_000, 0),
    number("filter_release_us", 5_000, 60_000_000, 300_000),
    number("attack_us", 1_000, 20_000_000, 4_000),
    number("decay_us", 5_000, 60_000_000, 1_000_000),
    number("sustain", 0, 1_000, 800),
    number("release_us", 5_000, 60_000_000, 250_000),
    number("lfo_milli_hz", 20, 20_000, 5_000),
    number("lfo_cents", 0, 100, 0),
    number("lfo_centi_octaves", 0, 400, 0),
    number("lfo_position", 0, 1_000, 0),
    number("velocity", 0, 1_000, 600),
    LEVEL,
];

const PRESETS: [(&str, SynthPreset); 5] = [
    ("saw", SynthPreset::Saw),
    ("bass", SynthPreset::Bass),
    ("pad", SynthPreset::Pad),
    ("pluck", SynthPreset::Pluck),
    ("glass", SynthPreset::Glass),
];

/// An instrument as its processor wants it.
#[derive(Debug, Clone, PartialEq)]
pub enum Sound {
    Organ {
        /// Where the notes are played.
        manual: Manual,
        settings: OrganSettings,
        /// The speed of its rotary speaker until a controller changes it, or
        /// `None` without the speaker.
        rotary: Option<RotarySpeed>,
    },
    ElectricPiano(PianoSettings),
    Synth(SynthSettings),
    Sampler {
        /// An SFZ file, or a folder of samples. Empty if none was chosen.
        library: PathBuf,
        /// The folder that all of its files have to be in, if that is not the
        /// one that holds the SFZ file.
        root: Option<PathBuf>,
    },
}

impl Sound {
    /// The lowest and the highest key it has.
    pub fn keys(&self) -> [u8; 2] {
        match self {
            Self::Organ {
                manual: Manual::Pedals,
                ..
            } => PEDAL_KEYS,
            Self::Organ { .. } => MANUAL_KEYS,
            Self::ElectricPiano(s) => s.kind.keys(),
            Self::Synth(_) | Self::Sampler { .. } => [0, 127],
        }
    }
}

impl InstrumentKind {
    pub const ALL: [Self; 4] = [Self::Organ, Self::ElectricPiano, Self::Synth, Self::Sampler];
    /// Those that need nothing from the disk.
    pub const MODELED: [Self; 3] = [Self::Organ, Self::ElectricPiano, Self::Synth];

    /// As in song files.
    pub fn name(self) -> &'static str {
        match self {
            Self::Organ => "organ",
            Self::ElectricPiano => "electric_piano",
            Self::Synth => "synth",
            Self::Sampler => "sampler",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    pub fn params(self) -> &'static [Param] {
        match self {
            Self::Organ => ORGAN,
            Self::ElectricPiano => ELECTRIC_PIANO,
            Self::Synth => SYNTH,
            Self::Sampler => SAMPLER,
        }
    }

    /// Named places to start from. The song does not remember which it was.
    pub fn presets(self) -> &'static [&'static str] {
        match self {
            Self::Synth => &["saw", "bass", "pad", "pluck", "glass"],
            _ => &[],
        }
    }

    /// Every setting of a new one, with those `given`.
    pub fn starting_settings(
        self,
        preset: Option<&str>,
        given: &Settings,
    ) -> Result<Settings, String> {
        let defaults = self.params().iter();
        let defaults = defaults.map(|p| (p.name.to_string(), p.default_value()));
        let mut out: Settings = defaults.collect();
        if let Some(name) = preset {
            let found = PRESETS.iter().find(|p| p.0 == name);
            let found = found.filter(|_| self == Self::Synth);
            let (_, preset) =
                found.ok_or_else(|| format!("{} has no preset {name:?}", self.name()))?;
            out.extend(synth_settings(&SynthSettings::of(*preset)));
        }
        let reed = given.get("model").and_then(Value::as_str) == Some("reed");
        if self == Self::ElectricPiano && reed {
            out.insert("pan".to_string(), false.into());
        }
        out.extend(given.clone());
        Ok(out)
    }

    pub(crate) fn check_new(self, settings: &Settings) -> Result<(), String> {
        settings::check_new(self.name(), self.params(), settings)
    }
}

/// `s` as in song files.
fn synth_settings(s: &SynthSettings) -> Settings {
    let mut out = Settings::new();
    let mut set = |name: &str, value: Value| out.insert(name.to_string(), value);
    let whole = |x: f64, unit: f64| Value::from((x * unit).round() as i64);
    for (o, i) in s.oscillators.iter().zip(1..) {
        set(&format!("osc{i}_wave"), WAVES[o.wave as usize].into());
        set(&format!("osc{i}_position"), whole(o.position, 1e3));
        set(&format!("osc{i}_level"), whole(o.level, 1e3));
        set(&format!("osc{i}_semitones"), o.semitones.into());
        set(&format!("osc{i}_cents"), whole(o.cents, 1.0));
    }
    let filter = match s.filter.kind {
        SynthFilterKind::LowPass => "low_24",
        SynthFilterKind::SoftLowPass => "low_12",
        SynthFilterKind::BandPass => "band",
        SynthFilterKind::HighPass => "high",
    };
    set("filter", filter.into());
    set("unison_voices", s.unison.into());
    let envelopes = [("filter_", s.filter_envelope), ("", s.envelope)];
    for (name, e) in envelopes {
        set(&format!("{name}attack_us"), whole(e.attack, 1e6));
        set(&format!("{name}decay_us"), whole(e.decay, 1e6));
        set(&format!("{name}sustain"), whole(e.sustain, 1e3));
        set(&format!("{name}release_us"), whole(e.release, 1e6));
    }
    for (name, value, unit) in [
        ("detune_cents", s.detune, 1.0),
        ("width", s.width, 1e3),
        ("cutoff_centi_hz", s.filter.cutoff_hz, 1e2),
        ("resonance", s.filter.resonance, 1e3),
        ("filter_envelope_centi_octaves", s.filter.envelope, 1e2),
        ("filter_follow_keys", s.filter.follow_keys, 1e3),
        ("filter_velocity_centi_octaves", s.filter.velocity, 1e2),
        ("lfo_milli_hz", s.lfo.hz, 1e3),
        ("lfo_cents", s.lfo.cents, 1.0),
        ("lfo_centi_octaves", s.lfo.octaves, 1e2),
        ("lfo_position", s.lfo.position, 1e3),
        ("velocity", s.velocity, 1e3),
    ] {
        set(name, whole(value, unit));
    }
    out
}

impl Instrument {
    /// The kind, or the name of one this version does not know.
    pub fn known_kind(&self) -> Result<InstrumentKind, &str> {
        InstrumentKind::from_name(&self.kind).ok_or(&self.kind)
    }

    /// Settings of a known kind that this version does not have, or cannot set
    /// to what they are set to. They are kept, and played as the default.
    pub fn unknown_settings(&self) -> Vec<String> {
        let Ok(kind) = self.known_kind() else {
            return Vec::new();
        };
        let mut out = settings::unknown(kind.params(), &self.settings);
        out.extend(self.extra.keys().cloned());
        out
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        match self.known_kind() {
            Ok(kind) => settings::check(kind.params(), &self.settings),
            Err(_) => Ok(()),
        }
    }

    /// Its level in hundredths of a dB.
    pub fn level_centi_db(&self) -> i32 {
        LEVEL.value_in(Some(&self.settings))
    }

    /// What plays it. What is not set, or not known, is the default. `None` for
    /// a kind this version does not know.
    pub fn sound(&self) -> Option<Sound> {
        let kind = self.known_kind().ok()?;
        let raw = |name: &str| {
            let param = kind.params().iter().find(|p| p.name == name);
            param.map_or(0, |p| p.value_in(Some(&self.settings)))
        };
        let on = |name: &str| raw(name) != 0;
        let scaled = |name: &str, unit: f64| f64::from(raw(name)) / unit;
        let share = |name: &str| scaled(name, 1e3);
        let file = |name: &str| {
            let known = kind.params().iter().find(|p| p.name == name);
            let value = self.settings.get(name);
            let value = value.filter(|v| known.is_some_and(|p| p.number(v).is_some()));
            PathBuf::from(value.and_then(Value::as_str).unwrap_or_default())
        };
        Some(match kind {
            InstrumentKind::Sampler => Sound::Sampler {
                library: file("library"),
                root: Some(file("library_root")).filter(|r| !r.as_os_str().is_empty()),
            },
            InstrumentKind::Organ => {
                let speed = match raw("rotary_speed") {
                    0 => RotarySpeed::Slow,
                    1 => RotarySpeed::Fast,
                    _ => RotarySpeed::Brake,
                };
                Sound::Organ {
                    manual: match raw("manual") {
                        0 => Manual::Upper,
                        1 => Manual::Lower,
                        _ => Manual::Pedals,
                    },
                    settings: OrganSettings {
                        upper: digits(raw("upper")),
                        lower: digits(raw("lower")),
                        pedals: digits(raw("pedals")),
                        percussion: Percussion {
                            on: on("percussion"),
                            third: on("percussion_harmonic"),
                            soft: on("percussion_soft"),
                            slow: on("percussion_slow"),
                        },
                        vibrato: match raw("vibrato") {
                            0 => Vibrato::Off,
                            1 => Vibrato::V1,
                            2 => Vibrato::V2,
                            3 => Vibrato::V3,
                            4 => Vibrato::C1,
                            5 => Vibrato::C2,
                            _ => Vibrato::C3,
                        },
                        click: share("click"),
                        drive: share("drive"),
                    },
                    rotary: on("rotary").then_some(speed),
                }
            }
            InstrumentKind::ElectricPiano => Sound::ElectricPiano(PianoSettings {
                kind: match raw("model") {
                    0 => PianoKind::Tine,
                    _ => PianoKind::Reed,
                },
                bark: share("bark"),
                bell: share("bell"),
                tremolo: share("tremolo"),
                tremolo_hz: scaled("tremolo_milli_hz", 1e3),
                pan: on("pan"),
            }),
            InstrumentKind::Synth => {
                let oscillator = |i: usize| {
                    let name = |what: &str| format!("osc{i}_{what}");
                    SynthOscillator {
                        wave: match raw(&name("wave")) {
                            0 => SynthWave::Analog,
                            1 => SynthWave::Pulse,
                            2 => SynthWave::Vocal,
                            _ => SynthWave::Glass,
                        },
                        position: share(&name("position")),
                        level: share(&name("level")),
                        semitones: raw(&name("semitones")) as i8,
                        cents: scaled(&name("cents"), 1.0),
                    }
                };
                let envelope = |of: &str| {
                    let name = |what: &str| format!("{of}{what}");
                    SynthEnvelope {
                        attack: scaled(&name("attack_us"), 1e6),
                        decay: scaled(&name("decay_us"), 1e6),
                        sustain: share(&name("sustain")),
                        release: scaled(&name("release_us"), 1e6),
                    }
                };
                Sound::Synth(SynthSettings {
                    oscillators: [oscillator(1), oscillator(2)],
                    unison: raw("unison_voices") as u8,
                    detune: scaled("detune_cents", 1.0),
                    width: share("width"),
                    filter: SynthFilter {
                        kind: match raw("filter") {
                            0 => SynthFilterKind::LowPass,
                            1 => SynthFilterKind::SoftLowPass,
                            2 => SynthFilterKind::BandPass,
                            _ => SynthFilterKind::HighPass,
                        },
                        cutoff_hz: scaled("cutoff_centi_hz", 1e2),
                        resonance: share("resonance"),
                        envelope: scaled("filter_envelope_centi_octaves", 1e2),
                        follow_keys: share("filter_follow_keys"),
                        velocity: scaled("filter_velocity_centi_octaves", 1e2),
                    },
                    filter_envelope: envelope("filter_"),
                    envelope: envelope(""),
                    lfo: SynthLfo {
                        hz: scaled("lfo_milli_hz", 1e3),
                        cents: scaled("lfo_cents", 1.0),
                        octaves: scaled("lfo_centi_octaves", 1e2),
                        position: share("lfo_position"),
                    },
                    velocity: share("velocity"),
                })
            }
        })
    }
}

/// The decimal digits of `n`, the last one last.
fn digits<const N: usize>(mut n: i32) -> [u8; N] {
    let mut out = [0; N];
    for digit in out.iter_mut().rev() {
        *digit = (n % 10) as u8;
        n /= 10;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Range;
    use serde_json::json;
    use tonewood_dsp::{MOD_HZ, SYNTH_CUTOFF_HZ, SYNTH_LFO_HZ};

    fn new(kind: InstrumentKind, preset: Option<&str>, given: Value) -> Instrument {
        let given: Settings = serde_json::from_value(given).expect("settings");
        kind.check_new(&given).expect("valid");
        Instrument {
            kind: kind.name().into(),
            settings: kind.starting_settings(preset, &given).expect("start"),
            extra: Default::default(),
        }
    }

    #[test]
    fn new_instruments_start_as_the_processors_do() {
        let sound = |kind, given| new(kind, None, given).sound().expect("known");
        assert_eq!(
            sound(InstrumentKind::Organ, json!({})),
            Sound::Organ {
                manual: Manual::Upper,
                settings: OrganSettings::default(),
                rotary: Some(RotarySpeed::Slow),
            }
        );
        for (name, kind) in [("tine", PianoKind::Tine), ("reed", PianoKind::Reed)] {
            let got = sound(InstrumentKind::ElectricPiano, json!({ "model": name }));
            assert_eq!(got, Sound::ElectricPiano(PianoSettings::of(kind)));
        }
        // All settings of a preset are there, to the last digit that is stored.
        for (name, preset) in PRESETS {
            let made = new(InstrumentKind::Synth, Some(name), json!({}));
            made.check().expect("in range");
            assert_eq!(made.settings.len(), SYNTH.len(), "{name}");
            let Some(Sound::Synth(mut got)) = made.sound() else {
                panic!("{name}");
            };
            let want = SynthSettings::of(preset);
            for (got, want) in got.oscillators.iter_mut().zip(want.oscillators) {
                assert!((got.position - want.position).abs() < 0.0005);
                got.position = want.position;
            }
            assert_eq!(got, want, "{name}");
        }
        let start = new(InstrumentKind::Synth, None, json!({}));
        assert_eq!(start, new(InstrumentKind::Synth, Some("saw"), json!({})));
        let names: Vec<_> = PRESETS.iter().map(|p| p.0).collect();
        assert_eq!(InstrumentKind::Synth.presets(), names);
        let none = Settings::new();
        let organ = InstrumentKind::Organ.starting_settings(Some("saw"), &none);
        assert!(organ.is_err());
    }

    #[test]
    fn every_setting_moves_the_sound() {
        for kind in InstrumentKind::ALL {
            let start = new(kind, None, json!({}));
            for param in kind.params() {
                let mut other = start.clone();
                let value = match param.range {
                    Range::Number(low, high, n) => json!(if n == high { low } else { high }),
                    Range::Choice(names, _) => json!(names[names.len() - 1]),
                    Range::Switch(on) => json!(!on),
                    Range::Drawbars(count, _) => json!("1".repeat(count)),
                    Range::Path => json!("/Samples/Piano.sfz"),
                };
                other.settings.insert(param.name.into(), value);
                other.check().expect("in range");
                let moved = other.sound() != start.sound()
                    || other.level_centi_db() != start.level_centi_db();
                assert!(moved, "{} {}", kind.name(), param.name);
            }
        }
    }

    #[test]
    fn values_arrive_where_they_belong() {
        let organ = new(
            InstrumentKind::Organ,
            None,
            json!({ "upper": "008765432", "pedals": "06", "manual": "lower",
                    "vibrato": "c3", "rotary_speed": "fast" }),
        );
        let Some(Sound::Organ {
            manual,
            settings,
            rotary,
        }) = organ.sound()
        else {
            panic!("an organ");
        };
        assert_eq!(settings.upper, [0, 0, 8, 7, 6, 5, 4, 3, 2]);
        assert_eq!(settings.pedals, [0, 6]);
        assert_eq!(settings.vibrato, Vibrato::C3);
        assert_eq!((manual, rotary), (Manual::Lower, Some(RotarySpeed::Fast)));
        for bad in [json!("88800000"), json!("888000009"), json!(888000000)] {
            let given = Settings::from([("upper".to_string(), bad.clone())]);
            assert!(InstrumentKind::Organ.check_new(&given).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_library_is_a_path_from_the_root() {
        let kind = InstrumentKind::Sampler;
        let made = new(kind, None, json!({ "library": "/Samples/Kit" }));
        let want = Sound::Sampler {
            library: "/Samples/Kit".into(),
            root: None,
        };
        assert_eq!(made.sound(), Some(want));
        for bad in [
            json!("Samples/Kit"),
            json!("../Kit"),
            json!("/a\0b"),
            json!(7),
            json!(format!("/{}", "a".repeat(2_000))),
        ] {
            let given = Settings::from([("library".to_string(), bad.clone())]);
            assert!(kind.check_new(&given).is_err(), "{bad}");
        }
    }

    #[test]
    fn ranges_are_those_of_the_processors() {
        for (kind, name, range, unit) in [
            (
                InstrumentKind::ElectricPiano,
                "tremolo_milli_hz",
                MOD_HZ,
                1e3,
            ),
            (
                InstrumentKind::Synth,
                "cutoff_centi_hz",
                SYNTH_CUTOFF_HZ,
                1e2,
            ),
            (InstrumentKind::Synth, "lfo_milli_hz", SYNTH_LFO_HZ, 1e3),
        ] {
            let param = kind.params().iter().find(|p| p.name == name);
            let Some(Range::Number(low, high, _)) = param.map(|p| p.range) else {
                panic!("{name}");
            };
            assert_eq!([low, high], range.map(|x| (x * unit).round() as i32));
        }
    }
}
