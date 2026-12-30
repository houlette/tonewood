//! `daw-cli project render` to the export formats, and as stems.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use tonewood_dsp::{
    read_bwf_wav, write_bwf_wav, ClearBand, SampleRate, StudioRoom, WavBitDepth, WavSpec,
};
use tonewood_project::model::{Extra, FadeOut};
use tonewood_project::{Id, Op, Position, Project, PPQ};

const WAIT: Duration = Duration::from_secs(60);

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("tw-export-song-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Two seconds of noise-like sound, peaking at `peak`.
fn noise(seed: u32, peak: f32) -> Vec<f32> {
    let mut state = seed;
    (0..96_000)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            peak * ((state >> 8) as f32 / 8_388_608.0 - 1.0)
        })
        .collect()
}

/// A voice, a guitar that stands back and makes room for it, and a bass, in a
/// room, over two bars of 4/4 at 120 BPM that fade out. Other parts are empty.
fn song(dir: &Path) -> (PathBuf, [Id; 3]) {
    let bundle = dir.join("Song.songproj");
    let mut p = Project::create(&bundle, "Song").unwrap();
    let arrangement = p.song().arrangements[0].id;
    let parts: [Id; 3] = [0, 1, 4].map(|i| p.song().parts[i].id);
    let [voice, guitar, bass] = parts;
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    let mut takes = Vec::new();
    for (i, name) in ["voice", "guitar", "bass"].iter().enumerate() {
        let file = format!("Audio/{name}.wav");
        let sound = noise(i as u32 + 1, 0.2);
        write_bwf_wav(bundle.join(&file), &spec, &[&sound]).unwrap();
        takes.push(Op::AddTake {
            file,
            name: (*name).to_string(),
            frames: sound.len() as u64,
            sample_rate: 48_000,
            channels: 1,
        });
    }
    takes.push(Op::AddSection {
        arrangement,
        index: 0,
        name: "Verse".into(),
        length_ticks: 8 * PPQ,
        time_signature: None,
    });
    let made = p.apply("Song", &takes).unwrap().created;
    let clips: Vec<Op> = parts
        .iter()
        .zip(&made)
        .map(|(&part, &take)| Op::AddClip {
            part,
            lane: None,
            take,
            at: Position::in_song(0),
            source_offset_frames: 0,
            length_frames: 96_000,
        })
        .collect();
    p.apply("Clips", &clips).unwrap();
    let mix = [
        Op::SetStudioRoom(StudioRoom::Plate),
        Op::SetDistance {
            part: voice,
            distance: 300,
        },
        Op::SetDistance {
            part: guitar,
            distance: 700,
        },
        Op::SetPan {
            part: guitar,
            pan: -500,
        },
        Op::SetMakeRoom {
            part: guitar,
            key: voice,
            band: ClearBand::Vocal,
            amount: Some(600),
        },
        Op::SetLevel {
            part: bass,
            centi_db: -300,
        },
        Op::SetFadeOut {
            arrangement,
            fade_out: Some(FadeOut {
                start_ticks_before_end: 4 * PPQ,
                end_ticks_before_end: 0,
                shape: "linear".into(),
                extra: Extra::new(),
            }),
        },
    ];
    p.apply("Mix", &mix).unwrap();
    p.close(WAIT).unwrap();
    (bundle, parts)
}

fn edit(bundle: &Path, op: Op) {
    let mut p = Project::open(bundle).unwrap();
    p.apply("Edit", &[op]).unwrap();
    p.close(WAIT).unwrap();
}

fn render(bundle: &Path, out: &Path, flags: &[&str]) -> (bool, String) {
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
    (output.status.success(), said)
}

fn ok(bundle: &Path, out: &Path, flags: &[&str]) -> String {
    let (success, said) = render(bundle, out, flags);
    assert!(success, "{said}");
    said
}

fn channels(path: &Path) -> Vec<Vec<f32>> {
    read_bwf_wav(path).unwrap().channels
}

/// The stems' names and sum, and the furthest the sum is from `mix`.
fn stems(folder: &Path, mix: &[Vec<f32>]) -> (Vec<String>, f32) {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let mut sum = vec![vec![0.0_f64; mix[0].len()]; 2];
    for name in &names {
        let stem = channels(&folder.join(name));
        for (sum, side) in sum.iter_mut().zip(&stem) {
            assert_eq!(side.len(), sum.len(), "{name}");
            sum.iter_mut()
                .zip(side)
                .for_each(|(s, &x)| *s += f64::from(x));
        }
    }
    let off = sum.iter().zip(mix).flat_map(|(a, b)| a.iter().zip(b));
    let off = off.fold(0.0_f32, |m, (&a, &b)| m.max((a as f32 - b).abs()));
    (names, off)
}

#[test]
fn stems_are_of_one_length_and_add_up_to_the_mix() {
    let dir = Temp::new("stems");
    let (bundle, [voice, ..]) = song(&dir.0);
    let mix_file = dir.0.join("mix.wav");
    ok(&bundle, &mix_file, &[]);
    let mix = channels(&mix_file);
    assert!(mix[0].len() > 96_000, "the room rings on");
    let folder = dir.0.join("stems");
    let said = ok(&bundle, &folder, &["--stems"]);
    assert!(said.contains("3 stems"), "{said}");
    assert!(said.contains("No stem for parts with nothing"), "{said}");
    let (names, off) = stems(&folder, &mix);
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(
        names[0].starts_with("01 ") && names[2].starts_with("05 "),
        "{names:?}"
    );
    // Rounding of 32-bit floats, under -110 dBFS.
    println!("stems are within {:.1} dBFS of the mix", 20.0 * off.log10());
    assert!(off < 3.0e-6, "{off}");
    // The fade-out is in each.
    for name in &names {
        let stem = channels(&folder.join(name));
        assert!(stem[0].last().unwrap().abs() < 1.0e-4, "{name}");
    }
    // Room is still made in the guitar's stem: it is not the guitar alone.
    let guitar = channels(&folder.join(&names[1]));
    edit(
        &bundle,
        Op::SetMute {
            part: voice,
            mute: true,
        },
    );
    ok(&bundle, &dir.0.join("without"), &["--stems"]);
    let alone = channels(&dir.0.join("without").join(&names[1]));
    assert_ne!(guitar, alone);
    // A muted part's stem is silent, and the others still add up.
    ok(&bundle, &mix_file, &[]);
    let (_, off) = stems(&dir.0.join("without"), &channels(&mix_file));
    assert!(off < 3.0e-6, "{off}");
    let silent = channels(&dir.0.join("without").join(&names[0]));
    assert!(silent[0].iter().all(|&x| x == 0.0));
}

#[test]
fn stems_refuse_what_would_not_add_up() {
    let dir = Temp::new("refused");
    let (bundle, _) = song(&dir.0);
    let folder = dir.0.join("stems");
    for flags in [
        &["--stems", "--limit", "-1"][..],
        &["--stems", "--format", "mp3"][..],
        &["--format", "flac"][..],
    ] {
        let (success, said) = render(&bundle, &folder, flags);
        assert!(!success, "{flags:?}: {said}");
    }
    let (success, said) = render(&bundle, &bundle.join("stems"), &["--stems"]);
    assert!(!success && said.contains("outside"), "{said}");
    assert!(!folder.exists() && !bundle.join("stems").exists());
    // Without its audio, no stem is written at all.
    fs::remove_file(bundle.join("Audio/bass.wav")).unwrap();
    let (success, said) = render(&bundle, &folder, &["--stems"]);
    assert!(!success, "{said}");
    assert_eq!(fs::read_dir(&folder).map_or(0, |d| d.count()), 0);
}

#[test]
fn a_song_renders_to_cd_and_flac_with_the_fade_in_place() {
    let dir = Temp::new("formats");
    let (bundle, _) = song(&dir.0);
    let floats = dir.0.join("mix.wav");
    ok(&bundle, &floats, &[]);
    let frames = channels(&floats)[0].len();
    let cd = dir.0.join("cd.wav");
    let said = ok(&bundle, &cd, &["--cd", "--limit", "-1"]);
    assert!(said.contains("TPDF dither"), "{said}");
    let file = fs::read(&cd).unwrap();
    let want = (frames * 147).div_ceil(160);
    assert_eq!(file.len(), 44 + 4 * want);
    // The last frames of the fade are all but silent.
    assert!(file[file.len() - 40..]
        .chunks(2)
        .all(|b| i16::from_le_bytes([b[0], b[1]]).abs() <= 8));
    ok(&bundle, &dir.0.join("cd2.wav"), &["--cd", "--limit", "-1"]);
    assert_eq!(fs::read(dir.0.join("cd2.wav")).unwrap(), file);

    let flac = dir.0.join("mix.flac");
    ok(&bundle, &flac, &[]);
    let mut reader = claxon::FlacReader::open(&flac).unwrap();
    assert_eq!(reader.streaminfo().samples, Some(frames as u64));
    // It holds what the 24-bit WAV holds.
    let wav = dir.0.join("mix24.wav");
    ok(&bundle, &wav, &["--bit-depth", "24"]);
    let wav = channels(&wav);
    for (i, got) in reader.samples().enumerate() {
        let want = (f64::from(wav[i % 2][i / 2]) * 8_388_607.0).round() as i32;
        assert_eq!(got.unwrap(), want, "sample {i}");
    }
    let folder = dir.0.join("flacs");
    ok(&bundle, &folder, &["--stems", "--format", "flac"]);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
}
