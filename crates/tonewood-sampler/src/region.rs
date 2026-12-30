//! One region of an instrument: when it plays, and how. Its fields are SFZ
//! opcodes, whose names and defaults they keep.

use std::sync::Arc;

use crate::note_name::note_number;

/// Of each kind of controller setting in one region.
const MOST_CONTROLLERS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trigger {
    Attack,
    Release,
    /// Release that does not wait for the pedal.
    ReleaseKey,
    First,
    Legato,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoopMode {
    None,
    OneShot,
    Continuous,
    Sustain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OffMode {
    Fast,
    Normal,
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Center {
    Key(i32),
    /// What the file says, or 60.
    Sample,
}

/// A controller and a range of its values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CcRange {
    pub cc: u8,
    pub lo: u8,
    pub hi: u8,
}

/// How far something moves as a controller goes from 0 to 127.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CcAmount {
    pub cc: u8,
    pub amount: f32,
}

/// Fades in, or out, as a value goes from `lo` to `hi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fade {
    pub lo: u8,
    pub hi: u8,
}

impl Fade {
    fn up(self, value: u8) -> f32 {
        if value >= self.hi {
            1.0
        } else if value <= self.lo {
            0.0
        } else {
            f32::from(value - self.lo) / f32::from(self.hi - self.lo)
        }
    }

    /// The gain of a fade in and a fade out.
    pub fn gain(fade_in: Fade, fade_out: Fade, value: u8, power: bool) -> f32 {
        // What is not faded out is 1 up to and including `lo`.
        let out = if value <= fade_out.lo {
            1.0
        } else {
            1.0 - fade_out.up(value)
        };
        let gain = fade_in.up(value) * out;
        if power {
            gain.sqrt()
        } else {
            gain
        }
    }
}

/// Seconds, and `sustain` and `start` from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EnvelopeTimes {
    pub delay: f32,
    pub start: f32,
    pub attack: f32,
    pub hold: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RegionSpec {
    /// As written, without the default path.
    pub sample: Option<Arc<str>>,

    pub keys: [i32; 2],
    pub velocities: [u8; 2],
    pub cc_ranges: Vec<CcRange>,
    pub random: [f32; 2],
    pub seq_length: u32,
    pub seq_position: u32,
    pub sw_range: Option<[i32; 2]>,
    pub sw_last: Option<i32>,
    pub sw_default: Option<i32>,
    pub trigger: Trigger,
    pub cc_triggers: Vec<CcRange>,

    pub group: i64,
    pub off_by: Option<i64>,
    pub off_mode: OffMode,
    pub off_secs: f32,

    pub center: Center,
    /// Cents.
    pub keytrack: f32,
    pub pitch_veltrack: f32,
    pub pitch_random: f32,
    pub tune: f32,
    pub transpose: i32,
    pub bend_up: f32,
    pub bend_down: f32,
    pub tune_cc: Vec<CcAmount>,

    pub volume_db: f32,
    /// Percent, like the next ones.
    pub amplitude: f32,
    pub veltrack: f32,
    pub velocity_curve: Vec<(u8, f32)>,
    /// dB per key.
    pub amp_keytrack: f32,
    pub amp_center: i32,
    pub amp_random_db: f32,
    pub pan: f32,
    pub volume_cc: Vec<CcAmount>,
    pub amplitude_cc: Vec<CcAmount>,
    pub pan_cc: Vec<CcAmount>,
    pub velocity_fades: [Fade; 2],
    pub velocity_fade_power: bool,
    pub key_fades: [Fade; 2],
    pub key_fade_power: bool,
    pub cc_fades_in: Vec<CcRange>,
    pub cc_fades_out: Vec<CcRange>,
    pub cc_fade_power: bool,
    /// dB per second that the note was held.
    pub rt_decay: f32,

    pub envelope: EnvelopeTimes,
    pub delay_secs: f32,
    pub offset: u64,
    pub offset_random: u64,
    /// The last frame that plays; negative for none at all.
    pub end: Option<i64>,
    pub loop_mode: Option<LoopMode>,
    pub loop_start: Option<u64>,
    pub loop_end: Option<u64>,
    pub sustain_pedal: bool,
}

impl Default for RegionSpec {
    fn default() -> Self {
        Self {
            sample: None,
            keys: [0, 127],
            velocities: [0, 127],
            cc_ranges: Vec::new(),
            random: [0.0, 1.0],
            seq_length: 1,
            seq_position: 1,
            sw_range: None,
            sw_last: None,
            sw_default: None,
            trigger: Trigger::Attack,
            cc_triggers: Vec::new(),
            group: 0,
            off_by: None,
            off_mode: OffMode::Fast,
            off_secs: 0.006,
            center: Center::Key(60),
            keytrack: 100.0,
            pitch_veltrack: 0.0,
            pitch_random: 0.0,
            tune: 0.0,
            transpose: 0,
            bend_up: 200.0,
            bend_down: -200.0,
            tune_cc: Vec::new(),
            volume_db: 0.0,
            amplitude: 100.0,
            veltrack: 100.0,
            velocity_curve: Vec::new(),
            amp_keytrack: 0.0,
            amp_center: 60,
            amp_random_db: 0.0,
            pan: 0.0,
            volume_cc: Vec::new(),
            amplitude_cc: Vec::new(),
            pan_cc: Vec::new(),
            velocity_fades: [Fade { lo: 0, hi: 0 }, Fade { lo: 127, hi: 127 }],
            velocity_fade_power: true,
            key_fades: [Fade { lo: 0, hi: 0 }, Fade { lo: 127, hi: 127 }],
            key_fade_power: true,
            cc_fades_in: Vec::new(),
            cc_fades_out: Vec::new(),
            cc_fade_power: true,
            rt_decay: 0.0,
            envelope: EnvelopeTimes {
                delay: 0.0,
                start: 0.0,
                attack: 0.0,
                hold: 0.0,
                decay: 0.0,
                sustain: 1.0,
                release: 0.0,
            },
            delay_secs: 0.0,
            offset: 0,
            offset_random: 0,
            end: None,
            loop_mode: None,
            loop_start: None,
            loop_end: None,
            sustain_pedal: true,
        }
    }
}

/// What became of an opcode.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Applied {
    Yes,
    /// Not known here, or not for this controller.
    Unknown,
    /// Known, but not with this value.
    BadValue,
}

fn number(value: &str) -> Option<f64> {
    value.parse::<f64>().ok().filter(|x| x.is_finite())
}

fn within(value: &str, low: f64, high: f64) -> Option<f32> {
    number(value).map(|x| x.clamp(low, high) as f32)
}

fn whole(value: &str, low: f64, high: f64) -> Option<i64> {
    number(value).map(|x| x.clamp(low, high) as i64)
}

/// 0 to 127, which higher and lower numbers are moved to.
fn seven_bits(value: &str) -> Option<u8> {
    whole(value, 0.0, 127.0).map(|x| x as u8)
}

fn frames(value: &str) -> Option<u64> {
    whole(value, 0.0, 1.0e12).map(|x| x as u64)
}

/// `locc64` as `locc` and 64. `None` without a number at the end.
fn numbered(name: &str) -> Option<(&str, u32)> {
    let digits = name.bytes().rev().take_while(u8::is_ascii_digit).count();
    let (stem, digits) = name.split_at(name.len() - digits);
    Some((stem, digits.parse().ok()?))
}

/// The setting for controller `cc`, added if there is none yet.
fn entry<T>(list: &mut Vec<T>, cc: u8, of: impl Fn(&T) -> u8, new: T) -> Option<&mut T> {
    match list.iter().position(|x| of(x) == cc) {
        Some(at) => list.get_mut(at),
        None if list.len() < MOST_CONTROLLERS => {
            list.push(new);
            list.last_mut()
        }
        None => None,
    }
}

fn set_range(list: &mut Vec<CcRange>, cc: u8, high: bool, value: u8) -> Option<()> {
    let new = CcRange { cc, lo: 0, hi: 127 };
    let range = entry(list, cc, |r| r.cc, new)?;
    *(if high { &mut range.hi } else { &mut range.lo }) = value;
    Some(())
}

fn set_amount(list: &mut Vec<CcAmount>, cc: u8, amount: f32) -> Option<()> {
    entry(list, cc, |a| a.cc, CcAmount { cc, amount })?.amount = amount;
    Some(())
}

/// Stores a value that could be read.
fn set<T>(place: &mut T, value: Option<T>) -> Option<()> {
    *place = value?;
    Some(())
}

impl RegionSpec {
    pub fn apply(&mut self, name: &str, value: &str) -> Applied {
        let known = match self.plain(name, value) {
            Applied::Unknown => self.numbered(name, value),
            applied => return applied,
        };
        match known {
            None => Applied::Unknown,
            Some(None) => Applied::BadValue,
            Some(Some(())) => Applied::Yes,
        }
    }

    fn plain(&mut self, name: &str, v: &str) -> Applied {
        let secs = |v| within(v, 0.0, 100.0);
        let percent = |v| within(v, 0.0, 100.0).map(|x| x / 100.0);
        let key = |v: &str| note_number(&v.to_ascii_lowercase());
        let env = &mut self.envelope;
        let done = match name {
            "sample" => set(&mut self.sample, Some(Some(v.into()))),
            "key" => key(v).map(|k| {
                self.keys = [k, k];
                self.center = Center::Key(k);
            }),
            "lokey" => set(&mut self.keys[0], key(v)),
            "hikey" => set(&mut self.keys[1], key(v)),
            "lovel" => set(&mut self.velocities[0], seven_bits(v)),
            "hivel" => set(&mut self.velocities[1], seven_bits(v)),
            "lorand" => set(&mut self.random[0], within(v, 0.0, 1.0)),
            "hirand" => set(&mut self.random[1], within(v, 0.0, 1.0)),
            "seq_length" => set(
                &mut self.seq_length,
                whole(v, 1.0, 1000.0).map(|x| x as u32),
            ),
            "seq_position" => set(
                &mut self.seq_position,
                whole(v, 1.0, 1000.0).map(|x| x as u32),
            ),
            "sw_lokey" => {
                key(v).map(|k| self.sw_range = Some([k, self.sw_range.map_or(127, |r| r[1])]))
            }
            "sw_hikey" => {
                key(v).map(|k| self.sw_range = Some([self.sw_range.map_or(0, |r| r[0]), k]))
            }
            "sw_last" => set(&mut self.sw_last, key(v).map(Some)),
            "sw_default" => set(&mut self.sw_default, key(v).map(Some)),
            "trigger" => set(
                &mut self.trigger,
                match v {
                    "attack" => Some(Trigger::Attack),
                    "release" => Some(Trigger::Release),
                    "release_key" => Some(Trigger::ReleaseKey),
                    "first" => Some(Trigger::First),
                    "legato" => Some(Trigger::Legato),
                    _ => None,
                },
            ),

            "group" | "polyphony_group" => set(&mut self.group, whole(v, -1.0e15, 1.0e15)),
            "off_by" | "offby" => set(&mut self.off_by, whole(v, -1.0e15, 1.0e15).map(Some)),
            "off_mode" => set(
                &mut self.off_mode,
                match v {
                    "fast" => Some(OffMode::Fast),
                    "normal" => Some(OffMode::Normal),
                    "time" => Some(OffMode::Time),
                    _ => None,
                },
            ),
            "off_time" => secs(v).map(|x| {
                self.off_secs = x;
                self.off_mode = OffMode::Time;
            }),

            "pitch_keycenter" if v == "sample" => {
                self.center = Center::Sample;
                Some(())
            }
            "pitch_keycenter" => set(&mut self.center, key(v).map(Center::Key)),
            "pitch_keytrack" => set(&mut self.keytrack, within(v, -1200.0, 1200.0)),
            "pitch_veltrack" => set(&mut self.pitch_veltrack, within(v, -9600.0, 9600.0)),
            "pitch_random" => set(&mut self.pitch_random, within(v, 0.0, 9600.0)),
            "tune" | "pitch" => set(&mut self.tune, within(v, -9600.0, 9600.0)),
            "transpose" => set(
                &mut self.transpose,
                whole(v, -127.0, 127.0).map(|x| x as i32),
            ),
            "bend_up" | "bendup" => set(&mut self.bend_up, within(v, -9600.0, 9600.0)),
            "bend_down" | "benddown" => set(&mut self.bend_down, within(v, -9600.0, 9600.0)),

            "volume" | "gain" => set(&mut self.volume_db, within(v, -144.0, 48.0)),
            "amplitude" => set(&mut self.amplitude, within(v, 0.0, 1000.0)),
            "amp_veltrack" => set(&mut self.veltrack, within(v, -100.0, 100.0)),
            "amp_keytrack" => set(&mut self.amp_keytrack, within(v, -96.0, 12.0)),
            "amp_keycenter" => set(&mut self.amp_center, key(v)),
            "amp_random" => set(&mut self.amp_random_db, within(v, 0.0, 24.0)),
            "pan" => set(&mut self.pan, within(v, -100.0, 100.0)),
            "xfin_lovel" => set(&mut self.velocity_fades[0].lo, seven_bits(v)),
            "xfin_hivel" => set(&mut self.velocity_fades[0].hi, seven_bits(v)),
            "xfout_lovel" => set(&mut self.velocity_fades[1].lo, seven_bits(v)),
            "xfout_hivel" => set(&mut self.velocity_fades[1].hi, seven_bits(v)),
            "xfin_lokey" => set(&mut self.key_fades[0].lo, key(v).map(|k| k.max(0) as u8)),
            "xfin_hikey" => set(&mut self.key_fades[0].hi, key(v).map(|k| k.max(0) as u8)),
            "xfout_lokey" => set(&mut self.key_fades[1].lo, key(v).map(|k| k.max(0) as u8)),
            "xfout_hikey" => set(&mut self.key_fades[1].hi, key(v).map(|k| k.max(0) as u8)),
            "xf_velcurve" => set(&mut self.velocity_fade_power, fade_curve(v)),
            "xf_keycurve" => set(&mut self.key_fade_power, fade_curve(v)),
            "xf_cccurve" => set(&mut self.cc_fade_power, fade_curve(v)),
            "rt_decay" => set(&mut self.rt_decay, within(v, 0.0, 200.0)),

            "ampeg_delay" => set(&mut env.delay, secs(v)),
            "ampeg_start" => set(&mut env.start, percent(v)),
            "ampeg_attack" => set(&mut env.attack, secs(v)),
            "ampeg_hold" => set(&mut env.hold, secs(v)),
            "ampeg_decay" => set(&mut env.decay, secs(v)),
            "ampeg_sustain" => set(&mut env.sustain, percent(v)),
            "ampeg_release" => set(&mut env.release, secs(v)),

            "delay" => set(&mut self.delay_secs, secs(v)),
            "offset" => set(&mut self.offset, frames(v)),
            "offset_random" => set(&mut self.offset_random, frames(v)),
            "end" => set(&mut self.end, whole(v, -1.0, 1.0e12).map(Some)),
            "loop_mode" | "loopmode" => set(
                &mut self.loop_mode,
                match v {
                    "no_loop" => Some(Some(LoopMode::None)),
                    "one_shot" => Some(Some(LoopMode::OneShot)),
                    "loop_continuous" => Some(Some(LoopMode::Continuous)),
                    "loop_sustain" => Some(Some(LoopMode::Sustain)),
                    _ => None,
                },
            ),
            "loop_start" | "loopstart" => set(&mut self.loop_start, frames(v).map(Some)),
            "loop_end" | "loopend" => set(&mut self.loop_end, frames(v).map(Some)),
            "sustain_sw" => set(
                &mut self.sustain_pedal,
                match v {
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => None,
                },
            ),
            _ => return Applied::Unknown,
        };
        match done {
            Some(()) => Applied::Yes,
            None => Applied::BadValue,
        }
    }

    /// Opcodes with a number at the end. The outer `None` means unknown, the
    /// inner one a bad value.
    fn numbered(&mut self, name: &str, value: &str) -> Option<Option<()>> {
        let (stem, number) = numbered(name)?;
        // Higher ones are not MIDI's, but stand for other things.
        let cc = u8::try_from(number).ok().filter(|n| *n <= 127)?;
        let amount = |limit: f64| within(value, -limit, limit);
        Some(match stem {
            "locc" | "hicc" => seven_bits(value)
                .and_then(|v| set_range(&mut self.cc_ranges, cc, stem == "hicc", v)),
            "on_locc" | "on_hicc" | "start_locc" | "start_hicc" => {
                let high = stem.ends_with("hicc");
                seven_bits(value).and_then(|v| set_range(&mut self.cc_triggers, cc, high, v))
            }
            "xfin_locc" | "xfin_hicc" => {
                let high = stem.ends_with("hicc");
                seven_bits(value).and_then(|v| set_range(&mut self.cc_fades_in, cc, high, v))
            }
            "xfout_locc" | "xfout_hicc" => {
                let high = stem.ends_with("hicc");
                seven_bits(value).and_then(|v| set_range(&mut self.cc_fades_out, cc, high, v))
            }
            "volume_oncc" | "volume_cc" | "gain_oncc" | "gain_cc" => {
                amount(144.0).and_then(|a| set_amount(&mut self.volume_cc, cc, a))
            }
            "amplitude_oncc" | "amplitude_cc" => {
                amount(1000.0).and_then(|a| set_amount(&mut self.amplitude_cc, cc, a))
            }
            "pan_oncc" | "pan_cc" => {
                amount(200.0).and_then(|a| set_amount(&mut self.pan_cc, cc, a))
            }
            "tune_oncc" | "tune_cc" | "pitch_oncc" | "pitch_cc" => {
                amount(9600.0).and_then(|a| set_amount(&mut self.tune_cc, cc, a))
            }
            "amp_velcurve_" => within(value, 0.0, 1.0).map(|gain| {
                match self.velocity_curve.binary_search_by_key(&cc, |p| p.0) {
                    Ok(at) => self.velocity_curve[at].1 = gain,
                    Err(at) => self.velocity_curve.insert(at, (cc, gain)),
                }
            }),
            _ => return None,
        })
    }

    /// Moves every key by the file's `note_offset` and `octave_offset`.
    pub fn shift_keys(&mut self, by: i32) {
        let shift = |key: &mut i32| {
            if *key >= 0 {
                *key += by;
            }
        };
        self.keys.iter_mut().for_each(shift);
        if let Center::Key(key) = &mut self.center {
            shift(key);
        }
        self.sw_range.iter_mut().flatten().for_each(shift);
        self.sw_last.iter_mut().for_each(shift);
        self.sw_default.iter_mut().for_each(shift);
    }

    /// The gain for how hard a key was hit.
    pub fn velocity_gain(&self, velocity: u8) -> f32 {
        let track = self.veltrack / 100.0;
        let velocity = if track < 0.0 {
            127 - velocity
        } else {
            velocity
        };
        let curve = if self.velocity_curve.is_empty() {
            (f32::from(velocity) / 127.0).powi(2)
        } else {
            let above = self.velocity_curve.partition_point(|p| p.0 < velocity);
            let low = match above {
                0 => (0, 0.0),
                i => self.velocity_curve[i - 1],
            };
            let high = self.velocity_curve.get(above).copied();
            let high = high.unwrap_or((127, 1.0));
            if high.0 <= low.0 || velocity >= high.0 {
                high.1
            } else {
                let part = f32::from(velocity - low.0) / f32::from(high.0 - low.0);
                low.1 + part * (high.1 - low.1)
            }
        };
        1.0 - track.abs() * (1.0 - curve)
    }

    /// The part of the gain that controllers fade.
    pub fn cc_fade(&self, cc: &[u8; 128]) -> f32 {
        let fade_in = self.cc_fades_in.iter().map(|r| {
            let fade = Fade { lo: r.lo, hi: r.hi };
            let none = Fade { lo: 127, hi: 127 };
            Fade::gain(fade, none, cc[usize::from(r.cc)], self.cc_fade_power)
        });
        let fade_out = self.cc_fades_out.iter().map(|r| {
            let fade = Fade { lo: r.lo, hi: r.hi };
            let none = Fade { lo: 0, hi: 0 };
            Fade::gain(none, fade, cc[usize::from(r.cc)], self.cc_fade_power)
        });
        fade_in.chain(fade_out).product()
    }
}

fn fade_curve(value: &str) -> Option<bool> {
    match value {
        "power" => Some(true),
        "gain" => Some(false),
        _ => None,
    }
}

/// The sum of what controllers add.
pub(crate) fn from_controllers(amounts: &[CcAmount], cc: &[u8; 128]) -> f32 {
    let of = |a: &CcAmount| a.amount * f32::from(cc[usize::from(a.cc)]) / 127.0;
    amounts.iter().map(of).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opcodes_are_read_and_bad_ones_told_apart() {
        let mut r = RegionSpec::default();
        for (name, value) in [
            ("key", "c#4"),
            ("pitch_keycenter", "F4"),
            ("lovel", "300"),
            ("locc64", "64"),
            ("gain_cc7", "-6"),
            ("end", "-1"),
            ("amp_velcurve_64", "0.5"),
        ] {
            assert_eq!(r.apply(name, value), Applied::Yes, "{name}");
        }
        assert_eq!((r.keys, r.center), ([61, 61], Center::Key(65)));
        assert_eq!(r.velocities[0], 127);
        assert_eq!(
            r.cc_ranges,
            [CcRange {
                cc: 64,
                lo: 64,
                hi: 127
            }]
        );
        assert_eq!(r.end, Some(-1));
        let before = r.clone();
        for (name, value) in [
            ("key", "H4"),
            ("volume", "loud"),
            ("volume", "nan"),
            ("volume", "inf"),
            ("trigger", ""),
            ("locc1", "x"),
        ] {
            assert_eq!(r.apply(name, value), Applied::BadValue, "{name}={value}");
        }
        for name in [
            "cutoff",
            "locc131",
            "locc99999999999",
            "",
            "7",
            "volume_onccx",
        ] {
            assert_eq!(r.apply(name, "1"), Applied::Unknown, "{name}");
        }
        assert_eq!(r, before);
        for cc in 0..200 {
            r.apply(&format!("pan_oncc{cc}"), "1");
        }
        assert_eq!(r.pan_cc.len(), MOST_CONTROLLERS);
    }

    #[test]
    fn velocity_curves_and_fades() {
        let mut r = RegionSpec::default();
        assert_eq!(r.velocity_gain(127), 1.0);
        assert!((r.velocity_gain(64) - 0.254).abs() < 1.0e-3);
        r.apply("amp_veltrack", "0");
        assert_eq!(r.velocity_gain(1), 1.0);
        r.apply("amp_veltrack", "100");
        r.apply("amp_velcurve_100", "1");
        assert_eq!((r.velocity_gain(50), r.velocity_gain(120)), (0.5, 1.0));
        r.apply("amp_veltrack", "-100");
        assert_eq!(r.velocity_gain(127), 0.0);

        let (up, down) = (Fade { lo: 20, hi: 40 }, Fade { lo: 60, hi: 80 });
        let at = |v| Fade::gain(up, down, v, false);
        assert_eq!(
            [at(20), at(30), at(50), at(70), at(80)],
            [0.0, 0.5, 1.0, 0.5, 0.0]
        );
        r.apply("xfin_hicc1", "127");
        r.apply("xfout_locc1", "0");
        let mut cc = [0; 128];
        cc[1] = 64;
        assert!((r.cc_fade(&cc) - 0.5).abs() < 0.01);
    }
}
