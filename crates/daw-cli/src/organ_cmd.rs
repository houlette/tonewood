//! `daw-cli organ` renders notes on the tonewheel organ to a file, and
//! `daw-cli rotary` puts a recording through the rotary speaker.

use std::path::{Path, PathBuf};

use tonewood_dsp::{
    compute_peak_dbfs, write_bwf_wav, Manual, Organ, OrganEvent, OrganSettings, Percussion,
    RotarySpeaker, RotarySpeed, SampleRate, TimedOrganEvent, Vibrato, WavBitDepth, WavSpec,
    MANUAL_KEYS, PEDAL_KEYS,
};

use crate::compress_cmd::{print_peak, read_sides, write_sides};

const BLOCK: usize = 256;
/// Notes without a length are let go this long before the end.
const TAIL_SECS: f64 = 0.2;

/// A key, when it goes down and for how long.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Held {
    manual: Manual,
    key: u8,
    start: f64,
    length: Option<f64>,
}

/// A change of the rotors' speed at a time.
type Change = (f64, RotarySpeed);

struct Args {
    output: PathBuf,
    depth: WavBitDepth,
    rate: SampleRate,
    seconds: f64,
    settings: OrganSettings,
    notes: Vec<Held>,
    rotary: Option<RotarySpeed>,
    changes: Vec<Change>,
}

fn number(flag: &str, value: &str, [low, high]: [f64; 2]) -> Result<f64, String> {
    value
        .parse()
        .ok()
        .filter(|x| (low..=high).contains(x))
        .ok_or_else(|| format!("{flag} takes a number from {low} to {high}"))
}

/// The MIDI number of a name like `C3`, `F#2` or `Bb4`; C4 is middle C.
fn key(name: &str) -> Option<u8> {
    let mut letters = name.chars();
    let mut key = match letters.next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let mut rest = letters.as_str();
    if let Some(after) = rest.strip_prefix('#') {
        (key, rest) = (key + 1, after);
    } else if let Some(after) = rest.strip_prefix('b') {
        (key, rest) = (key - 1, after);
    }
    let octave: i32 = rest.parse().ok().filter(|o| (-1..=9).contains(o))?;
    u8::try_from(key + 12 * (octave + 1)).ok()
}

/// A list like `C3,E3@0.5,G3@1+0.25`: each note, when it starts and how long it
/// is held, in seconds.
fn notes(manual: Manual, list: &str) -> Result<Vec<Held>, String> {
    let [low, high] = if manual == Manual::Pedals {
        PEDAL_KEYS
    } else {
        MANUAL_KEYS
    };
    list.split(',')
        .map(|item| {
            let (name, when) = item.split_once('@').unwrap_or((item, "0"));
            let (start, length) = match when.split_once('+') {
                Some((start, length)) => (start, Some(length)),
                None => (when, None),
            };
            let key = key(name)
                .filter(|k| (low..=high).contains(k))
                .ok_or_else(|| {
                    format!("'{name}' is not a key of the {manual:?} (MIDI {low} to {high})")
                })?;
            Ok(Held {
                manual,
                key,
                start: number("a note's start", start, [0.0, 600.0])?,
                length: length
                    .map(|l| number("a note's length", l, [0.0, 600.0]))
                    .transpose()?,
            })
        })
        .collect()
}

fn drawbars<const N: usize>(flag: &str, value: &str) -> Result<[u8; N], String> {
    let digits: Vec<u8> = value
        .bytes()
        .filter(|b| (b'0'..=b'8').contains(b))
        .map(|b| b - b'0')
        .collect();
    match <[u8; N]>::try_from(digits) {
        Ok(bars) if value.len() == N => Ok(bars),
        _ => Err(format!("{flag} takes {N} digits from 0 to 8")),
    }
}

fn percussion(value: &str) -> Result<Percussion, String> {
    let mut p = Percussion {
        on: true,
        ..Percussion::default()
    };
    for word in value.split(',') {
        match word {
            "2nd" => p.third = false,
            "3rd" => p.third = true,
            "normal" => p.soft = false,
            "soft" => p.soft = true,
            "fast" => p.slow = false,
            "slow" => p.slow = true,
            other => return Err(format!("percussion has no '{other}'")),
        }
    }
    Ok(p)
}

fn vibrato(value: &str) -> Result<Vibrato, String> {
    Ok(match value {
        "off" => Vibrato::Off,
        "v1" => Vibrato::V1,
        "v2" => Vibrato::V2,
        "v3" => Vibrato::V3,
        "c1" => Vibrato::C1,
        "c2" => Vibrato::C2,
        "c3" => Vibrato::C3,
        other => return Err(format!("no vibrato '{other}': off, v1-v3 or c1-c3")),
    })
}

fn speed(value: &str) -> Result<RotarySpeed, String> {
    Ok(match value {
        "slow" => RotarySpeed::Slow,
        "fast" => RotarySpeed::Fast,
        "brake" => RotarySpeed::Brake,
        other => return Err(format!("no rotary speed '{other}': slow, fast or brake")),
    })
}

/// Like `fast@2.0`.
fn change(value: &str) -> Result<Change, String> {
    let (to, at) = value
        .split_once('@')
        .ok_or("a change of speed is written like fast@2.0")?;
    Ok((number("a change's time", at, [0.0, 600.0])?, speed(to)?))
}

fn depth(value: &str) -> Result<WavBitDepth, String> {
    match value {
        "32f" => Ok(WavBitDepth::Float32),
        "24" => Ok(WavBitDepth::Pcm24),
        other => Err(format!("unsupported bit depth '{other}'")),
    }
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut output = None;
    let mut out = Args {
        output: PathBuf::new(),
        depth: WavBitDepth::Float32,
        rate: SampleRate::Hz48000,
        seconds: 4.0,
        settings: OrganSettings::default(),
        notes: Vec::new(),
        rotary: None,
        changes: Vec::new(),
    };
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        let s = &mut out.settings;
        match flag.as_str() {
            "--output" => output = Some(value.into()),
            "--bit-depth" => out.depth = depth(&value)?,
            "--sample-rate" => {
                let hz = value.parse().map_err(|_| "invalid sample rate")?;
                out.rate = SampleRate::try_from_hz(hz).map_err(|e| e.to_string())?;
            }
            "--duration-secs" => out.seconds = number(&flag, &value, [0.1, 600.0])?,
            "--notes" => out.notes.extend(notes(Manual::Upper, &value)?),
            "--lower-notes" => out.notes.extend(notes(Manual::Lower, &value)?),
            "--pedals" => out.notes.extend(notes(Manual::Pedals, &value)?),
            "--drawbars" => s.upper = drawbars(&flag, &value)?,
            "--lower-drawbars" => s.lower = drawbars(&flag, &value)?,
            "--pedal-drawbars" => s.pedals = drawbars(&flag, &value)?,
            "--percussion" => s.percussion = percussion(&value)?,
            "--vibrato" => s.vibrato = vibrato(&value)?,
            "--click" => s.click = number(&flag, &value, [0.0, 1.0])?,
            "--drive" => s.drive = number(&flag, &value, [0.0, 1.0])?,
            "--rotary" => out.rotary = Some(speed(&value)?),
            "--rotary-change" => out.changes.push(change(&value)?),
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    out.output = output.ok_or("--output is required")?;
    if out.notes.is_empty() {
        return Err("give at least one of --notes, --lower-notes and --pedals".to_string());
    }
    if !out.changes.is_empty() && out.rotary.is_none() {
        return Err("--rotary-change needs --rotary for the speed to start at".to_string());
    }
    out.changes.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

fn render(args: &Args) -> [Vec<f32>; 2] {
    let sr = args.rate.as_f64();
    let frames = (args.seconds * sr).round() as usize;
    let frame = |secs: f64| (secs * sr).round() as usize;
    let mut events = Vec::new();
    for held in &args.notes {
        let Held { manual, key, .. } = *held;
        let end = held
            .length
            .map_or(args.seconds - TAIL_SECS, |length| held.start + length);
        events.push((frame(held.start), OrganEvent::NoteOn { manual, key }));
        events.push((
            frame(end.max(held.start)),
            OrganEvent::NoteOff { manual, key },
        ));
    }
    // Stable, so that a note of no length is still let go after it goes down.
    events.sort_by_key(|e| e.0);

    let mut organ = Organ::new(args.rate, args.settings);
    let mut rotary = args.rotary.map(|speed| {
        let mut rotary = RotarySpeaker::new(args.rate);
        rotary.set_speed(speed);
        rotary.reset();
        rotary
    });
    let mut changes = args.changes.iter().map(|&(t, s)| (frame(t), s)).peekable();
    let mut audio = [vec![0.0; frames], vec![0.0; frames]];
    let mut next = 0;
    let mut at = 0;
    while at < frames {
        while let Some((_, speed)) = changes.next_if(|c| c.0 <= at) {
            if let Some(rotary) = &mut rotary {
                rotary.set_speed(speed);
            }
        }
        let mut len = BLOCK.min(frames - at);
        if let Some(&(change, _)) = changes.peek() {
            len = len.min(change - at);
        }
        let mut here = Vec::new();
        while let Some(&(when, event)) = events.get(next).filter(|e| e.0 < at + len) {
            here.push(TimedOrganEvent {
                offset: (when - at) as u32,
                event,
            });
            next += 1;
        }
        let [left, right] = &mut audio;
        let (left, right) = (&mut left[at..at + len], &mut right[at..at + len]);
        organ.process(left, right, &here);
        if let Some(rotary) = &mut rotary {
            rotary.process(left, right);
        }
        at += len;
    }
    audio
}

fn write(output: &Path, spec: &WavSpec, audio: &[Vec<f32>; 2]) -> Result<(), String> {
    if let Some(folder) = output.parent() {
        std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    write_bwf_wav(output, spec, &[&audio[0], &audio[1]])
        .map_err(|e| format!("{}: {e}", output.display()))
}

pub fn run_organ_cmd(args: Vec<String>) -> Result<(), String> {
    let args = parse(args)?;
    let audio = render(&args);
    let spec = WavSpec::new(args.rate, 2, args.depth);
    write(&args.output, &spec, &audio)?;
    println!("Wrote {} ({} Hz)", args.output.display(), args.rate.as_hz());
    print_peak(
        audio
            .iter()
            .map(|c| compute_peak_dbfs(c))
            .fold(f64::NEG_INFINITY, f64::max),
    );
    Ok(())
}

pub fn run_rotary_cmd(args: Vec<String>) -> Result<(), String> {
    let (mut input, mut output, mut out_depth) = (None, None, WavBitDepth::Float32);
    let mut first = RotarySpeed::Slow;
    let mut changes = Vec::new();
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--input" => input = Some(PathBuf::from(value)),
            "--output" => output = Some(PathBuf::from(value)),
            "--bit-depth" => out_depth = depth(&value)?,
            "--speed" => first = speed(&value)?,
            "--change" => changes.push(change(&value)?),
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    let input = input.ok_or("--input is required")?;
    let output = output.ok_or("--output is required")?;
    changes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut wav, mut audio) = read_sides(&input, &output)?;
    // A mono recording comes out in stereo, as two microphones hear it.
    wav.channels = audio.to_vec();
    wav.spec.channels = 2;
    let rate = wav.spec.sample_rate;
    let mut rotary = RotarySpeaker::new(rate);
    rotary.set_speed(first);
    rotary.reset();
    let [left, right] = &mut audio;
    let mut at = 0;
    for (secs, to) in changes {
        let next = ((secs * rate.as_f64()).round() as usize).clamp(at, left.len());
        rotary.process(&mut left[at..next], &mut right[at..next]);
        rotary.set_speed(to);
        at = next;
    }
    rotary.process(&mut left[at..], &mut right[at..]);
    wav.spec.bit_depth = out_depth;
    let peak = write_sides(&output, &wav, &audio)?;
    println!("Wrote {} ({} Hz)", output.display(), rate.as_hz());
    print_peak(peak);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Args, String> {
        let all = "--output a.wav ".to_string() + text;
        parse(all.split(' ').map(String::from).collect())
    }

    #[test]
    fn notes_and_settings_are_read_and_checked() {
        let args = read("--notes C4,F#3@0.5,Bb2@1+0.25 --pedals C1 --drawbars 888000001 --percussion 3rd,soft --vibrato c3").unwrap();
        let keys: Vec<_> = args.notes.iter().map(|n| (n.key, n.start)).collect();
        assert_eq!(keys, [(60, 0.0), (54, 0.5), (46, 1.0), (24, 0.0)]);
        assert_eq!(args.notes[2].length, Some(0.25));
        assert_eq!(args.settings.upper, [8, 8, 8, 0, 0, 0, 0, 0, 1]);
        assert!(args.settings.percussion.third && args.settings.percussion.soft);
        assert_eq!(args.settings.vibrato, Vibrato::C3);
        for bad in [
            "",
            "--notes H3",
            "--notes C1",
            "--pedals C4",
            "--notes C4@-1",
            "--notes C4 --drawbars 88800000",
            "--notes C4 --drawbars 988000000",
            "--notes C4 --drive 2",
            "--notes C4 --rotary-change fast@1",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
