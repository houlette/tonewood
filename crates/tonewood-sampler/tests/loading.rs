//! Reading instruments: folders, SFZ text, and files that are broken or mean
//! harm.

mod common;

use common::*;
use tonewood_sampler::{read_sample_info, Instrument, LoadOptions, Mapping};

/// A decaying note with partials, as from a string.
fn note(number: f64, frames: usize) -> Wav {
    let hz = 440.0 * ((number - 69.0) / 12.0).exp2();
    let mut audio = sine(hz, 48_000, frames);
    for (x, y) in audio.iter_mut().zip(sine(2.0 * hz, 48_000, frames)) {
        *x += 0.4 * y;
    }
    Wav::new(audio)
}

/// How often the left side crosses zero upwards in a second.
fn pitch(instrument: &std::sync::Arc<Instrument>, key: u8) -> usize {
    let (audio, _) = play(instrument, &[(0, on(key, 100))], 48_000);
    audio[0]
        .windows(2)
        .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
        .count()
}

fn folder_options(mapping: Mapping) -> LoadOptions {
    LoadOptions {
        mapping,
        ..LoadOptions::default()
    }
}

#[test]
fn defines_includes_comments_and_paths() {
    let folder = Folder::new();
    folder.wav("Samples/Kick C#1 (loud).wav", &level(0.25, 9_000));
    folder.wav("Samples/b.wav", &level(0.5, 9_000));
    folder.write(
        "parts/kick.sfz",
        "<region> key=$KEY$KEYB sample=Kick C#1 (loud).wav // the kick\r\n",
    );
    let instrument = folder
        .load(
            "\u{feff}// A kit /* not a comment\r
            #define $KEY 3\r
            #define $KEYB 6\r
            #define $DIR Samples
            <control> default_path=$DIR\\ note_offset=1 label_cc1=Room
            <global> /* over
            two lines */ amp_veltrack=0 pitch_keytrack=0 cutoff=500 cutoff=200 volume=much
            <group>#include \"parts/kick.sfz\"
            <group><region>sample=b.wav lokey=c4 hikey=c4
            <curve> curve_index=7 v000=0 <region> sample=*sine <region> key=3 <region> sample=no.wav",
        )
        .unwrap();
    let report = instrument.report();
    assert_eq!((report.regions, report.samples), (2, 2), "{report:?}");
    assert_eq!(report.ignored.get("cutoff"), Some(&2));
    assert_eq!(report.ignored.len(), 2, "{report:?}");
    assert_eq!(report.problem_count, 4, "{report:?}");
    // The longer name wins, so the kick is on 36 and not on 3; and all are moved.
    for (key, want) in [(37, 0.25), (7, 0.0), (61, 0.5), (60, 0.0)] {
        let (audio, _) = play(&instrument, &[(0, on(key, 1))], 100);
        assert_eq!(audio[0][99], want, "key {key}");
    }
}

#[test]
fn a_loop_and_root_in_the_file_are_used() {
    let folder = Folder::new();
    let mut wav = level(0.5, 9_600);
    wav.smpl = Some((72, Some([100, 199])));
    folder.wav("a.wav", &wav);
    let instrument = folder
        .load("<region> sample=a.wav pitch_keycenter=sample")
        .unwrap();
    let (audio, _) = play(&instrument, &[(0, on(60, 127))], 48_000);
    assert!((audio[0][47_999] - 0.5).abs() < 1.0e-6);
    let instrument = folder
        .load("<region> sample=a.wav loop_mode=no_loop")
        .unwrap();
    let (audio, _) = play(&instrument, &[(0, on(60, 127))], 48_000);
    assert_eq!(audio[0][47_999], 0.0);
}

#[test]
fn nothing_outside_the_folder_is_read() {
    let folder = Folder::new();
    folder.wav("secret.wav", &level(0.5, 100));
    folder.write("secret.txt", "<region> sample=a.wav");
    folder.wav("kit/a.wav", &level(0.5, 100));
    let outside = folder.path("secret.wav");
    let names = [
        "../secret.wav".to_string(),
        "..\\secret.wav".to_string(),
        "x/../../secret.wav".to_string(),
        "../../../../../../../../etc/hostname".to_string(),
        outside.display().to_string(),
        "C:\\secret.wav".to_string(),
        "a\0.wav".to_string(),
    ];
    let options = LoadOptions::default();
    for name in &names {
        let file = folder.write("kit/k.sfz", format!("<region> sample={name}"));
        let error = failure(load(&file, &options));
        let clear = error.contains("outside") || error.contains("relative");
        assert!(clear, "{name}: {error}");

        let file = folder.write("kit/k.sfz", format!("#include \"{name}\""));
        let error = failure(load(&file, &options));
        let clear = error.contains("outside") || error.contains("relative");
        assert!(clear && error.contains("line 1"), "{name}: {error}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, folder.path("kit/link.wav")).unwrap();
        let file = folder.write("kit/k.sfz", "<region> sample=link.wav");
        assert!(failure(load(&file, &options)).contains("outside"));
    }

    // Unless the folder above is allowed.
    let file = folder.write("kit/k.sfz", "<region> sample=../secret.wav");
    let root = LoadOptions {
        root: Some(folder.0.clone()),
        ..LoadOptions::default()
    };
    load(&file, &root).unwrap();
}

#[test]
fn includes_and_definitions_cannot_run_away() {
    let folder = Folder::new();
    folder.write("a.sfz", "#include \"b.sfz\"");
    folder.write("b.sfz", "\n#include \"a.sfz\"");
    assert!(failure(folder.load("#include \"a.sfz\"")).contains("includes itself"));
    assert!(failure(folder.load("#include \"test.sfz\"")).contains("includes itself"));

    for i in 0..30 {
        let next = format!("#include \"d{}.sfz\"\n", i + 1);
        folder.write(&format!("d{i}.sfz"), next);
    }
    assert!(failure(folder.load("#include \"d0.sfz\"")).contains("deep"));

    for i in 0..14 {
        let next = format!("#include \"e{}.sfz\"\n", i + 1).repeat(2);
        folder.write(&format!("e{i}.sfz"), next);
    }
    folder.write("e14.sfz", "");
    assert!(failure(folder.load("#include \"e0.sfz\"")).contains("too many includes"));

    let mut doubling = String::from("#define $A0 xxxxxxxx\n");
    for i in 0..60 {
        doubling += &format!("#define $A{} $A{i}$A{i}\n", i + 1);
    }
    assert!(failure(folder.load(&doubling)).contains("too long"));

    folder.wav("a.wav", &level(0.5, 100));
    let many = format!("<global> sample=a.wav {}", "<region>".repeat(40_000));
    assert!(failure(folder.load(&many)).contains("regions"));
    let long = "// \n".repeat(5 << 20);
    assert!(failure(folder.load(&long)).contains("longer than"));
    for (text, why) in [
        ("", "nothing to play"),
        ("<region", "'>'"),
        ("#include a.sfz", "quotes"),
        ("#define KEY 3", "$NAME"),
        ("#include \"none.sfz\"", "line 1"),
        ("<region> sample=a.wav offset=100", "after its end"),
    ] {
        let error = failure(folder.load(text));
        assert!(error.contains(why), "{text}: {error}");
    }
}

#[test]
fn broken_samples_are_told_apart() {
    let folder = Folder::new();
    let good = level(0.5, 1_000).bytes();
    let patched = |at: usize, with: &[u8]| {
        let mut bytes = good.clone();
        bytes[at..at + with.len()].copy_from_slice(with);
        bytes
    };
    let zero_chunks = [&good[..12], &[0; 80_000][..]].concat();
    for (what, bytes, why) in [
        ("empty", vec![], "too short"),
        ("text", b"this is not a sound file".to_vec(), "no RIFF"),
        ("flac", b"fLaC\0\0\0\x22aaaaaaaaaaaaaaa".to_vec(), "no RIFF"),
        ("no chunks", good[..12].to_vec(), "no fmt"),
        ("cut off", good[..200].to_vec(), "longer than the file"),
        ("huge data", patched(40, &[0xFF; 4]), "longer than the file"),
        ("huge fmt", patched(16, &[0xFF; 4]), "longer than the file"),
        ("short fmt", patched(16, &[2, 0, 0, 0]), "short fmt"),
        ("empty data", patched(40, &[0; 4]), "no audio"),
        ("no channels", patched(22, &[0, 0]), "0 channels"),
        (
            "many channels",
            patched(22, &[0xFF, 0xFF]),
            "65535 channels",
        ),
        ("0 Hz", patched(24, &[0; 4]), "0 Hz"),
        ("4 GHz", patched(24, &[0xFF; 4]), "Hz"),
        ("odd bits", patched(34, &[13, 0]), "13 bits"),
        ("MP3 inside", patched(20, &[0x55, 0]), "0x55"),
        ("endless chunks", zero_chunks, "longer than the file"),
    ] {
        let path = folder.write("bad.wav", bytes);
        let error = read_sample_info(&path).expect_err(what).to_string();
        assert!(error.contains(why), "{what}: {error}");
        let error = failure(folder.load("<region> sample=bad.wav"));
        assert!(
            error.contains("nothing to play: bad.wav"),
            "{what}: {error}"
        );
    }
    // One bad sample does not stop the others.
    folder.wav("a.wav", &level(0.5, 1_000));
    let instrument = folder
        .load("<region> sample=bad.wav <region> sample=a.wav <region> sample=bad.wav")
        .unwrap();
    assert_eq!(
        (
            instrument.report().regions,
            instrument.report().problem_count
        ),
        (1, 1)
    );
}

#[test]
fn numbers_that_are_none_stay_in_the_file() {
    let folder = Folder::new();
    let mut wav = level(0.5, 1_000);
    wav.audio[10] = f32::NAN;
    wav.audio[11] = f32::INFINITY;
    wav.audio[12] = 1.0e30;
    folder.wav("a.wav", &wav);
    let instrument = folder
        .load("<region> sample=a.wav pitch_keycenter=61")
        .unwrap();
    let (audio, _) = play(&instrument, &[(0, on(60, 127))], 2_000);
    assert!(audio[0].iter().all(|x| x.abs() < 100.0));
}

#[test]
fn memory_is_bounded() {
    let folder = Folder::new();
    let mut sfz = String::new();
    for i in 0..60 {
        folder.wav(&format!("{i}.wav"), &level(0.5, 20_000));
        sfz += &format!("<region> sample={i}.wav key={i}\n");
    }
    let file = folder.write("k.sfz", sfz);
    let of = |max_preload_bytes| {
        let options = LoadOptions {
            max_preload_bytes,
            ..LoadOptions::default()
        };
        load(&file, &options)
    };
    let full = of(1 << 30).unwrap();
    assert_eq!(full.report().preload_bytes, 60 * 4 * 8_192);
    assert_eq!(full.report().sample_bytes, 60 * 4 * 20_000);
    let less = of(1_000_000).unwrap();
    assert!((500_000..=1_000_000).contains(&less.report().preload_bytes));
    let (audio, stats) = play(&less, &[(0, on(5, 127))], 19_000);
    assert_eq!((audio[0][18_999] > 0.0, stats.missed_frames), (true, 0));
    assert!(failure(of(400_000)).contains("memory"));
}

#[test]
fn a_folder_with_note_names_becomes_keys() {
    let folder = Folder::new();
    for (name, number) in [("C3", 48.0), ("C4", 60.0), ("C5", 72.0)] {
        for (layer, gain) in [(1, 0.1), (2, 1.0)] {
            let mut wav = note(number, 96_000);
            wav.audio.iter_mut().for_each(|x| *x *= gain);
            folder.wav(&format!("Piano_{name}_v{layer}.wav"), &wav);
        }
    }
    folder.write("readme.txt", "hello");
    let instrument = load(&folder.0, &LoadOptions::default()).unwrap();
    let report = instrument.report();
    assert_eq!((report.regions, report.problem_count), (6, 0), "{report:?}");
    for (key, hz) in [
        (48, 130.8),
        (60, 261.6),
        (65, 349.2),
        (67, 392.0),
        (84, 1046.5),
    ] {
        let heard = pitch(&instrument, key) as f64;
        assert!((heard - hz).abs() < 0.02 * hz + 1.0, "key {key}: {heard}");
    }
    let peak = |velocity| {
        let (audio, _) = play(&instrument, &[(0, on(60, velocity))], 5_000);
        audio[0].iter().fold(0.0_f32, |p, x| p.max(x.abs()))
    };
    // From one layer to the next, far more than by the velocity itself.
    assert!(peak(64) > 8.0 * peak(63));
}

#[test]
fn names_with_another_middle_c_are_put_right() {
    let folder = Folder::new();
    for (name, number) in [("C2", 48.0), ("F2", 53.0), ("C3", 60.0), ("F3", 65.0)] {
        folder.wav(&format!("Rhodes {name}.wav"), &note(number, 96_000));
    }
    let instrument = load(&folder.0, &LoadOptions::default()).unwrap();
    assert!((pitch(&instrument, 60) as f64 - 261.6).abs() < 3.0);
    assert!(instrument.report().problems[0].contains("C3"));
}

#[test]
fn a_folder_without_names_is_listened_to() {
    let folder = Folder::new();
    // The second one is 30 cents sharp.
    for (i, number) in [45.0, 57.3, 69.0].into_iter().enumerate() {
        folder.wav(&format!("take {i}.wav"), &note(number, 96_000));
    }
    let instrument = load(&folder.0, &LoadOptions::default()).unwrap();
    assert!((pitch(&instrument, 57) as f64 - 220.0).abs() < 1.5);

    // With a drum among them, they are pads from 36 on.
    folder.wav("aaa.wav", &Wav::new(noise(2_000)));
    let pads = load(&folder.0, &LoadOptions::default()).unwrap();
    let (audio, _) = play(&pads, &[(0, on(36, 127)), (10, off(36))], 2_000);
    assert_eq!(audio[0], noise(2_000));
    assert!((pitch(&pads, 37) as f64 - 110.0).abs() < 1.5);
    assert_eq!(pitch(&pads, 40), 0);

    let keys = load(&folder.0, &folder_options(Mapping::Keys)).unwrap();
    assert_eq!((keys.report().regions, keys.report().problem_count), (3, 1));
}

#[test]
fn drum_folders_become_pads() {
    let folder = Folder::new();
    // "A1" and "A2" are takes here, not notes.
    for (i, name) in ["Kick 2", "Kick 10", "Snare A1", "hat"].iter().enumerate() {
        folder.wav(&format!("{name}.WAV"), &level(0.1 * (i + 1) as f32, 1_000));
    }
    let pads = load(&folder.0, &LoadOptions::default()).unwrap();
    let heard = [36, 37, 38, 39].map(|key| {
        let (audio, _) = play(&pads, &[(0, on(key, 127))], 100);
        (10.0 * audio[0][50]).round() as i32
    });
    assert_eq!(heard, [4, 1, 2, 3]);

    let empty = Folder::new();
    assert!(failure(load(&empty.0, &LoadOptions::default())).contains("no WAV"));
    assert!(load(&empty.0.join("none"), &LoadOptions::default()).is_err());
}

struct Random(u32);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as usize % n
    }
}

/// Damaged files and nonsense opcodes, played: no panic, and nothing that is
/// not a number.
#[test]
fn nonsense_does_no_harm() {
    let folder = Folder::new();
    let mut wav = Wav::new(noise(20_000));
    (wav.bits, wav.channels) = (16, 2);
    wav.smpl = Some((61, Some([500, 8_900])));
    let good = wav.bytes();
    folder.write("b.wav", &good);
    let mut random = Random(7);
    let names = [
        "key",
        "lokey",
        "hikey",
        "lovel",
        "hivel",
        "offset",
        "offset_random",
        "end",
        "loop_start",
        "loop_end",
        "loop_mode",
        "tune",
        "transpose",
        "pitch_keycenter",
        "pitch_keytrack",
        "pitch_random",
        "volume",
        "amplitude",
        "pan",
        "ampeg_attack",
        "ampeg_decay",
        "ampeg_sustain",
        "ampeg_release",
        "ampeg_hold",
        "ampeg_delay",
        "ampeg_start",
        "delay",
        "seq_length",
        "seq_position",
        "lorand",
        "hirand",
        "group",
        "off_by",
        "off_mode",
        "off_time",
        "trigger",
        "sw_last",
        "sw_lokey",
        "sw_hikey",
        "sw_default",
        "locc1",
        "hicc64",
        "on_hicc1",
        "volume_oncc1",
        "tune_oncc1",
        "pan_oncc1",
        "amp_velcurve_9",
        "xfin_locc1",
        "xfout_hivel",
        "xfin_lovel",
        "xfout_lokey",
        "rt_decay",
        "bend_up",
        "amp_keytrack",
        "amp_random",
        "amp_veltrack",
        "sustain_sw",
        "note_offset",
        "set_cc1",
        "default_path",
        "$X",
        "",
    ];
    let values = [
        "0",
        "1",
        "-1",
        "60",
        "127",
        "128",
        "-1e99",
        "1e99",
        "NaN",
        "c4",
        "0.003",
        "9000",
        "19999",
        "8191",
        "8192",
        "loop_sustain",
        "loop_continuous",
        "one_shot",
        "normal",
        "release",
        "first",
        "sample",
        "",
        "off",
        "-50",
        "3",
        "$X",
    ];
    let mut loaded = 0;
    for round in 0..300 {
        let mut bytes = good.clone();
        for _ in 0..random.below(4) {
            // Mostly in the headers, at either end.
            let at = random.below(48);
            let at = if random.below(3) == 0 {
                good.len() - 1 - at
            } else {
                at
            };
            bytes[at] = random.below(256) as u8;
        }
        bytes.truncate(bytes.len() - random.below(2) * random.below(bytes.len()));
        folder.write("a.wav", bytes);
        let mut sfz = String::from("#define $X 5\n");
        for _ in 0..random.below(8) + 1 {
            let header = [
                "<region>",
                "<region>",
                "<group>",
                "<global>",
                "<control>",
                "<",
            ];
            sfz += header[random.below(if round % 9 == 0 { 6 } else { 5 })];
            sfz += [" sample=a.wav", " sample=b.wav", " sample=b.wav", ""][random.below(4)];
            for _ in 0..random.below(9) {
                let (name, value) = (
                    names[random.below(names.len())],
                    values[random.below(values.len())],
                );
                sfz += &format!(" {name}={value}");
            }
            sfz += "\n";
        }
        let Ok(instrument) = folder.load(&sfz) else {
            continue;
        };
        loaded += 1;
        let mut events = Vec::new();
        for i in 0..30 {
            let key = random.below(128) as u8;
            events.push((
                i * 700,
                match random.below(6) {
                    0 => cc([1, 64][random.below(2)], key),
                    1 => bend(128 * u16::from(key)),
                    2 | 3 => off([5, 60, 61, key][random.below(4)]),
                    _ => on(
                        [5, 60, 61, key][random.below(4)],
                        random.below(127) as u8 + 1,
                    ),
                },
            ));
        }
        let (audio, stats) = play_in_blocks(&instrument, &events, 30_000, 128, 12);
        assert!(
            audio.iter().flatten().all(|x| x.is_finite()),
            "round {round}: {sfz}"
        );
        assert_eq!(stats.disk_errors, 0, "round {round}: {sfz}");
    }
    assert!(loaded > 80, "{loaded}");

    // Text of random bytes.
    let pieces: &[&[u8]] = &[
        b"<region>",
        b"sample=",
        b"b.wav",
        b"#define",
        b"#include ",
        b"\"",
        b"$",
        b"=",
        b" ",
        b"\n",
        b"/*",
        b"//",
        b"\xff",
        b"\xc3\xa9",
        b"<",
        b">",
        b"\0",
        b"key",
    ];
    for _ in 0..2_000 {
        let text: Vec<u8> = (0..random.below(40))
            .flat_map(|_| pieces[random.below(pieces.len())].to_vec())
            .collect();
        let file = folder.write("x.sfz", &text);
        let _ = Instrument::load(file, &LoadOptions::default());
    }
}
