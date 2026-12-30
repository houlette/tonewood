//! `daw-cli project render` as a user runs it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use tonewood_dsp::{read_bwf_wav, write_bwf_wav, LoudnessMeter, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::model::{CurvePoint, Extra, FadeOut, Target};
use tonewood_project::{Id, Op, Position, Project, PPQ};

const WAIT: Duration = Duration::from_secs(60);

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("tonewood_render_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A loud take used twice: a pickup into the first section and, at the same
/// time as it, a clip that doubles it over full scale.
fn song(dir: &Path) -> PathBuf {
    let bundle = dir.join("Song.songproj");
    let mut p = Project::create(&bundle, "Song").unwrap();
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    write_bwf_wav(bundle.join("Audio/loud.wav"), &spec, &[&[0.75; 48_000]]).unwrap();
    let take = p
        .apply(
            "Take",
            &[Op::AddTake {
                file: "Audio/loud.wav".into(),
                name: "Loud".into(),
                frames: 48_000,
                sample_rate: 48_000,
                channels: 1,
            }],
        )
        .unwrap()
        .created[0];
    let arrangement = p.song().arrangements[0].id;
    let section = p
        .apply(
            "Section",
            &[Op::AddSection {
                arrangement,
                index: 0,
                name: "Verse".into(),
                length_ticks: 8 * PPQ,
                time_signature: None,
            }],
        )
        .unwrap()
        .created[0];
    for part in 0..2 {
        let part = p.song().parts[part].id;
        p.apply(
            "Clip",
            &[Op::AddClip {
                part,
                lane: None,
                take,
                at: Position::in_section(section, -PPQ),
                source_offset_frames: 0,
                length_frames: 48_000,
            }],
        )
        .unwrap();
    }
    p.close(WAIT).unwrap();
    bundle
}

fn render(bundle: &Path, out: &Path, flags: &[&str]) -> (Output, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_daw-cli"))
        .args(["project", "render"])
        .arg(bundle)
        .arg("--out")
        .arg(out)
        .args(flags)
        .output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output, said)
}

#[test]
fn a_pickup_is_announced_and_a_hot_mix_warned_about() {
    let dir = Temp::new("pickup");
    let bundle = song(&dir.0);
    let out = dir.0.join("out/mix.wav");
    let (output, said) = render(&bundle, &out, &[]);
    assert!(output.status.success(), "{said}");
    for words in [
        "starts 24000 frames (0.500 s) before",
        "peak 3.52 dBFS",
        "LUFS, loudest 3 s",
        "dBTP",
        "above 0 dBFS",
    ] {
        assert!(said.contains(words), "{words}: {said}");
    }
    let wav = read_bwf_wav(&out).unwrap();
    assert_eq!(wav.spec.time_reference, 0);
    assert!(wav.spec.description.contains("24000 frames before"));
    // Pickup half a second early, then silence to the end of the two bars.
    assert_eq!(wav.channels[0].len(), 24_000 + 192_000);
    assert_eq!(wav.channels[0][..48_000], vec![1.5; 48_000]);
    assert!(wav.channels[1][48_000..].iter().all(|&x| x == 0.0));

    let (output, said) = render(&bundle, &out, &["--bit-depth", "24"]);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("the file is clipped"), "{said}");
    assert_eq!(read_bwf_wav(&out).unwrap().channels[0][0], 1.0);
    // The song plays at its takes' rate and the file is converted.
    let (output, said) = render(&bundle, &out, &["--sample-rate", "44100"]);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("from 48000 Hz to 44100 Hz"), "{said}");
    assert!(said.contains("starts 22050 frames"), "{said}");
    let wav = read_bwf_wav(&out).unwrap();
    assert_eq!(wav.spec.sample_rate, SampleRate::Hz44100);
    assert_eq!(wav.channels[0].len(), 22_050 + 176_400);
}

#[test]
fn a_limited_render_stays_under_the_ceiling_and_in_place() {
    let dir = Temp::new("limit");
    let bundle = song(&dir.0);
    let read = |name: &str, flags: &[&str]| {
        let out = dir.0.join(name);
        let (output, said) = render(&bundle, &out, flags);
        assert!(output.status.success(), "{said}");
        (read_bwf_wav(&out).unwrap().channels, said)
    };
    let (plain, _) = read("plain.wav", &["--gain-db", "-6"]);
    let (left_alone, said) = read("alone.wav", &["--gain-db", "-6", "--limit", "-1"]);
    assert!(said.contains("by 0.0 dB at most"), "{said}");
    assert!(left_alone == plain, "a quiet mix was changed or moved");

    let (hot, said) = read("hot.wav", &["--gain-db", "6", "--limit", "-1"]);
    assert!(said.contains("limited to -1.00 dBTP, by 1"), "{said}");
    assert!(!said.contains("warning"), "{said}");
    assert_eq!(hot[0].len(), plain[0].len());
    let ceiling = 10.0_f32.powf(-1.0 / 20.0);
    assert!(hot[0].iter().all(|x| x.abs() <= ceiling));
    // The clips end where they did.
    assert!(hot[0][47_999] > 0.5 && hot[0][48_000] == 0.0);

    let out = dir.0.join("refused.wav");
    for flags in [["--limit", "1"], ["--limit", "NaN"], ["--gain-db", "inf"]] {
        let (output, said) = render(&bundle, &out, &flags);
        assert!(!output.status.success() && said.contains("from"), "{said}");
    }
    assert!(!out.exists());
}

#[test]
fn missing_audio_is_refused_unless_allowed() {
    let dir = Temp::new("missing");
    let bundle = song(&dir.0);
    fs::remove_file(bundle.join("Audio/loud.wav")).unwrap();
    let out = dir.0.join("mix.wav");
    fs::write(&out, b"an earlier render").unwrap();
    let (output, said) = render(&bundle, &out, &[]);
    assert!(!output.status.success());
    assert!(said.contains("Audio/loud.wav is missing"), "{said}");
    assert_eq!(fs::read(&out).unwrap(), b"an earlier render");
    let (output, said) = render(&bundle, &out, &["--allow-missing"]);
    assert!(output.status.success(), "{said}");
    assert!(
        said.contains("warning: Audio/loud.wav is missing"),
        "{said}"
    );
    assert!(read_bwf_wav(&out).unwrap().channels[0]
        .iter()
        .all(|&x| x == 0.0));
    // Nothing is left beside it.
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}

#[test]
fn nothing_is_written_into_the_song() {
    let dir = Temp::new("inside");
    let bundle = song(&dir.0);
    let take = bundle.join("Audio/loud.wav");
    let before = fs::read(&take).unwrap();
    for out in [
        take.clone(),
        bundle.join("mix.wav"),
        bundle.join("new/mix.wav"),
    ] {
        let (output, said) = render(&bundle, &out, &[]);
        assert!(!output.status.success(), "{said}");
        assert!(said.contains("outside the .songproj"), "{said}");
    }
    assert!(!bundle.join("new").exists() && !bundle.join("mix.wav").exists());
    // Links to a take are replaced, not written through.
    for (name, soft) in [("soft.wav", true), ("hard.wav", false)] {
        let out = dir.0.join(name);
        if soft {
            std::os::unix::fs::symlink(&take, &out).unwrap();
        } else {
            fs::hard_link(&take, &out).unwrap();
        }
        let (output, said) = render(&bundle, &out, &[]);
        assert!(output.status.success(), "{said}");
    }
    assert_eq!(fs::read(&take).unwrap(), before);
}

/// A 400 Hz tone on two bars of 4/4 at 120 BPM and 8 bars more.
fn tone_song(dir: &Path) -> (PathBuf, Id, Id, [Id; 2]) {
    let bundle = dir.join("Tone.songproj");
    let mut p = Project::create(&bundle, "Tone").unwrap();
    let frames = 10 * 96_000;
    let step = std::f64::consts::TAU * 400.0 / 48_000.0;
    let tone: Vec<f32> = (0..frames)
        .map(|i| (0.5 * (step * f64::from(i)).sin()) as f32)
        .collect();
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    write_bwf_wav(bundle.join("Audio/tone.wav"), &spec, &[&tone]).unwrap();
    let arrangement = p.song().arrangements[0].id;
    let part = p.song().parts[0].id;
    let section = |name: &str, index, bars: i64| Op::AddSection {
        arrangement,
        index,
        name: name.into(),
        length_ticks: 4 * PPQ * bars,
        time_signature: None,
    };
    let ops = [
        Op::AddTake {
            file: "Audio/tone.wav".into(),
            name: "Tone".into(),
            frames: frames as u64,
            sample_rate: 48_000,
            channels: 1,
        },
        section("Verse", 0, 2),
        section("Chorus", 1, 8),
    ];
    let made = p.apply("Song", &ops).unwrap().created;
    let clip = Op::AddClip {
        part,
        lane: None,
        take: made[0],
        at: Position::in_song(0),
        source_offset_frames: 0,
        length_frames: frames as u64,
    };
    p.apply("Clip", &[clip]).unwrap();
    p.close(WAIT).unwrap();
    (bundle, arrangement, part, [made[1], made[2]])
}

#[test]
fn section_mixes_curves_and_the_fade_out_are_in_the_render() {
    let dir = Temp::new("automation");
    let (bundle, arrangement, part, [verse, chorus]) = tone_song(&dir.0);
    let out = dir.0.join("mix.wav");
    // Hot enough that the limiter works throughout.
    let flags = ["--gain-db", "9", "--limit", "-1"];
    let (_, said) = render(&bundle, &out, &flags);
    assert!(said.contains("limited to"), "{said}");
    let level = |wav: &Path| read_bwf_wav(wav).unwrap().channels[0].clone();
    let whole = level(&out);

    let apply = |ops: &[Op]| {
        let mut p = Project::open(&bundle).unwrap();
        p.apply("Mix", ops).unwrap();
        p.close(WAIT).unwrap();
    };
    let fade_out = Some(FadeOut {
        start_ticks_before_end: 16 * PPQ,
        end_ticks_before_end: 4 * PPQ,
        shape: "linear".into(),
        extra: Extra::new(),
    });
    let fade = Op::SetFadeOut {
        arrangement,
        fade_out,
    };
    apply(&[fade]);
    let (output, said) = render(&bundle, &out, &flags);
    assert!(output.status.success(), "{said}");
    assert!(!said.contains("note:"), "{said}");
    let faded = level(&out);
    let (start, end) = (6 * 96_000, 9 * 96_000);
    assert_eq!(faded.len(), end, "nothing is rendered after the fade");
    assert_eq!(faded[..start], whole[..start]);
    for (frame, (&x, &before)) in faded.iter().zip(&whole).enumerate().skip(start) {
        // After the limiter, or it would let go as the song gets quieter.
        let gain = 1.0 - (frame - start) as f64 / (end - start) as f64;
        let want = f64::from(before) * gain;
        // The limiter does not see what follows the last frame, but still
        // holds its ceiling of -1 dB.
        if frame < end - 1000 {
            assert!((f64::from(x) - want).abs() < 1e-6, "{frame}: {x} {want}");
        } else {
            assert!(f64::from(x.abs()) <= 0.8913 * gain, "{frame}: {x}");
        }
    }
    // The loudness it says is that of the file, fade and all.
    let measured = |audio: &[f32]| {
        let mut meter = LoudnessMeter::new(SampleRate::Hz48000);
        meter.process(audio, audio);
        meter.finish().integrated
    };
    assert!(measured(&faded) < measured(&whole) - 0.5);
    let words = format!("loudness {:.1} LUFS", measured(&faded));
    assert!(said.contains(&words), "{words}: {said}");

    // Two decibels down in the verse, a ride in the chorus, and something from
    // a later version.
    let target = |control: &str| Target::new(Some(part), control);
    let point = |tick, value| CurvePoint {
        tick,
        value,
        extra: Extra::new(),
    };
    apply(&[
        Op::SetFadeOut {
            arrangement,
            fade_out: None,
        },
        Op::SetAdjustment {
            arrangement,
            section: verse,
            target: target("level"),
            value: Some(-200),
        },
        Op::SetCurve {
            arrangement,
            section: Some(chorus),
            target: target("level"),
            points: vec![point(0, 0), point(32 * PPQ, -1200)],
        },
        Op::SetAdjustment {
            arrangement,
            section: verse,
            target: target("shimmer"),
            value: Some(3),
        },
    ]);
    let (output, said) = render(&bundle, &out, &[]);
    assert!(output.status.success(), "{said}");
    assert!(
        said.contains("note: this version cannot change \"shimmer\""),
        "{said}"
    );
    let mixed = level(&out);
    // The tone peaks every 120 frames, from frame 30.
    let peak_db = |frame: usize| 20.0 * f64::from(mixed[frame] / 0.5).log10();
    for (frame, want) in [
        (30, -2.0),
        (189_510, -2.0),
        (192_030, 0.0),
        (576_030, -6.0),
        (959_910, -12.0),
    ] {
        let got = peak_db(frame);
        assert!((got - want).abs() < 0.01, "{frame}: {got} dB");
    }
}
