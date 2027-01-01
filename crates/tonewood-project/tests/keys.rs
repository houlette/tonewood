//! What was played on a keyboard, put into a song.

use std::time::Duration;

use tonewood_dsp::SampleRate;
use tonewood_project::{
    without_notes, Op, PlayedControl, PlayedKey, PlayedKeys, Position, Project, Stretch, PPQ,
};

const WAIT: Duration = Duration::from_secs(20);

#[test]
fn played_keys_come_into_the_section_they_were_played_in_as_one_step() {
    let dir = std::env::temp_dir().join(format!("tonewood_keys_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    let mut p = Project::create(dir.join("Keys.songproj"), "Keys").expect("song");
    let arrangement = p.song().arrangements[0].id;
    let mut sections = Vec::new();
    for (index, name) in ["Verse", "Chorus"].into_iter().enumerate() {
        let add = Op::AddSection {
            arrangement,
            index,
            name: name.into(),
            length_ticks: 4 * PPQ,
            time_signature: None,
        };
        sections.push(p.apply("Section", &[add]).expect("section").created[0]);
    }
    let before = p.song().clone();
    // At 120 bpm a quarter note is 24000 frames; the chorus starts at 96000.
    let mut played = PlayedKeys {
        part: 4,
        rate: SampleRate::Hz48000,
        at: 96_000 + 24_000,
        frames: 48_000,
        keys: vec![
            PlayedKey {
                start: 12_000,
                frames: 24_000,
                key: 60,
                velocity: 90,
            },
            // Held past the end of what is kept.
            PlayedKey {
                start: 36_000,
                frames: 90_000,
                key: 67,
                velocity: 1,
            },
        ],
        controls: vec![PlayedControl {
            frame: 24_000,
            controller: 64,
            value: 127,
        }],
    };
    p.place_keys("Kept", &played, WAIT).expect("placed");
    let clip = &p.song().note_clips[0];
    assert_eq!(clip.at, Position::in_section(sections[1], PPQ * 3 / 2));
    assert_eq!((clip.part, clip.length_ticks), (4, PPQ * 3 / 2));
    let notes: Vec<_> = (clip.notes.iter())
        .map(|n| (n.tick, n.length_ticks, n.key, n.velocity))
        .collect();
    assert_eq!(notes, [(0, PPQ, 60, 90), (PPQ, PPQ / 2, 67, 1)]);
    let control = &clip.controls[0];
    assert_eq!(
        (control.tick, control.controller, control.value),
        (PPQ / 2, 64, 127)
    );
    let piano = p.song().part(4).and_then(|p| p.instrument.clone());
    assert_eq!(piano.expect("a piano").kind, "electric_piano");

    // An instrument that is there stays.
    let organ = Op::SetInstrument {
        owner: 4,
        kind: tonewood_project::InstrumentKind::Organ,
        preset: None,
        settings: Default::default(),
    };
    p.apply("Organ", &[organ]).expect("organ");
    p.place_keys("Kept", &played, WAIT).expect("placed again");
    let kind = |p: &Project| {
        p.song()
            .part(4)
            .and_then(|p| Some(p.instrument.as_ref()?.kind.clone()))
    };
    assert_eq!(kind(&p).as_deref(), Some("organ"));
    for _ in 0..3 {
        p.undo().expect("undo");
    }
    assert_eq!(*p.song(), before);

    played.keys.clear();
    assert!(p.place_keys("Kept", &played, WAIT).is_err());
    played.part = 99;
    assert!(p.place_keys("Kept", &played, WAIT).is_err());
    assert_eq!(*p.song(), before);
    drop(p);
    std::fs::remove_dir_all(&dir).expect("removed");
}

/// What is kept has half a second before its first note: at 160 bpm, more than
/// a beat of the section before.
#[test]
fn played_keys_go_along_with_the_section_they_were_played_in() {
    let dir = std::env::temp_dir().join(format!("tonewood_keys_move_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    let mut p = Project::create(dir.join("Keys.songproj"), "Keys").expect("song");
    let arrangement = p.song().arrangements[0].id;
    let tempo = Op::SetTempo { milli_bpm: 160_000 };
    p.apply("Tempo", &[tempo]).expect("tempo");
    let mut sections = Vec::new();
    for (index, name) in ["Verse", "Chorus"].into_iter().enumerate() {
        let add = Op::AddSection {
            arrangement,
            index,
            name: name.into(),
            length_ticks: 4 * PPQ,
            time_signature: None,
        };
        sections.push(p.apply("Section", &[add]).expect("section").created[0]);
    }
    // A beat is 18000 frames, and the chorus starts at 72000.
    for early in [0, 900] {
        let before = p.song().clone();
        let played = PlayedKeys {
            part: 4,
            rate: SampleRate::Hz48000,
            at: 72_000 - 24_000 - early,
            frames: 72_000,
            keys: vec![PlayedKey {
                start: 24_000,
                frames: 18_000,
                key: 60,
                velocity: 90,
            }],
            // Down before the first note, so down as it starts.
            controls: vec![PlayedControl {
                frame: 0,
                controller: 64,
                value: 127,
            }],
        };
        p.place_keys("Kept", &played, WAIT).expect("placed");
        assert_eq!(p.song().note_clips[0].controls[0].tick, 0);
        let first = Op::MoveSection {
            arrangement,
            section: sections[1],
            to_index: 0,
        };
        p.arrange("Chorus first", &[first]).expect("moved");
        let clip = &p.song().note_clips[0];
        let ahead = early as i64 * PPQ / 18_000;
        assert_eq!(clip.at, Position::in_section(sections[1], -ahead));
        assert_eq!(clip.notes[0].tick, 0);
        p.undo().expect("undo");
        p.undo().expect("undo");
        assert_eq!(*p.song(), before);
    }
    drop(p);
    std::fs::remove_dir_all(&dir).expect("removed");
}

fn beats(beats: f64) -> u64 {
    (beats * 24_000.0) as u64
}

/// Two bars of four beats, with nothing in them.
fn two_sections(tag: &str) -> (std::path::PathBuf, Project, [u64; 2]) {
    let dir = std::env::temp_dir().join(format!("tonewood_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    let mut p = Project::create(dir.join("Keys.songproj"), "Keys").expect("song");
    let arrangement = p.song().arrangements[0].id;
    let sections = [0, 1].map(|index| {
        let add = Op::AddSection {
            arrangement,
            index,
            name: format!("Section {index}"),
            length_ticks: 4 * PPQ,
            time_signature: None,
        };
        p.apply("Section", &[add]).expect("section").created[0]
    });
    (dir, p, sections)
}

/// Keys as (beat struck, beats held, key), from a lead of one beat on.
fn pass(at: f64, length: f64, keys: &[(f64, f64, u8)]) -> PlayedKeys {
    PlayedKeys {
        part: 4,
        rate: SampleRate::Hz48000,
        at: beats(at),
        frames: beats(length + 1.0),
        keys: keys
            .iter()
            .map(|&(on, held, key)| PlayedKey {
                start: beats(on - at + 1.0),
                frames: beats(held),
                key,
                velocity: 90,
            })
            .collect(),
        controls: Vec::new(),
    }
}

/// Every note the song has: the beat it is struck on, how long, and its key.
fn sounding(song: &tonewood_project::Song, sections: [u64; 2]) -> Vec<(f64, f64, u8)> {
    let beat = |ticks: i64| ticks as f64 / PPQ as f64;
    let mut all = Vec::new();
    for clip in &song.note_clips {
        let index = sections.iter().position(|s| Some(*s) == clip.at.section);
        let start = index.expect("a section") as i64 * 4 * PPQ + clip.at.tick;
        for n in &clip.notes {
            let length = n.length_ticks.min(clip.length_ticks - n.tick);
            all.push((beat(start + n.tick), beat(length), n.key));
        }
    }
    all.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
    all
}

const ALL: Stretch = Stretch {
    from: 0,
    to: u64::MAX,
};

#[test]
fn a_new_pass_takes_the_place_of_the_notes_it_was_played_over() {
    let (dir, mut p, sections) = two_sections("pass");
    let lead = beats(1.0);
    let first = [
        (0.0, 1.0, 60),
        (2.0, 4.0, 62),
        (6.5, 1.0, 64),
        (7.0, 1.0, 65),
    ];
    p.record_keys("One", &pass(0.0, 8.0, &first), lead, ALL, WAIT)
        .expect("one");
    assert_eq!(sounding(p.song(), sections), first);
    let whole = p.song().clone();

    // Only beats 4 to 6 were played over. What is held into them ends there,
    // and is struck again after them only if much of it is left.
    p.record_keys("Two", &pass(4.0, 2.0, &[(4.5, 1.0, 72)]), lead, ALL, WAIT)
        .expect("two");
    let expected = [
        (0.0, 1.0, 60),
        (2.0, 2.0, 62),
        (4.5, 1.0, 72),
        (6.5, 1.0, 64),
        (7.0, 1.0, 65),
    ];
    assert_eq!(sounding(p.song(), sections), expected);
    // The same is silent while it is played.
    let stretch = Stretch {
        from: beats(4.0),
        to: beats(6.0),
    };
    let left = without_notes(&whole, 4, SampleRate::Hz48000, stretch).expect("left");
    let mut quiet = expected.to_vec();
    quiet.remove(2);
    assert_eq!(sounding(&left, sections), quiet);
    // Another part's stay, and far past the end is no trouble.
    let other = without_notes(&whole, 5, SampleRate::Hz48000, ALL).expect("other");
    assert_eq!(sounding(&other, sections), first);
    let none = without_notes(&whole, 4, SampleRate::Hz48000, ALL).expect("none");
    assert_eq!(none.note_clips, []);

    // A pass without notes changes nothing, and each pass is one step.
    let before = p.song().clone();
    let silent = p.record_keys("No", &pass(0.0, 8.0, &[]), lead, ALL, WAIT);
    assert!(silent.is_err());
    assert_eq!(*p.song(), before);
    p.undo().expect("undo");
    assert_eq!(*p.song(), whole);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn only_the_chosen_bars_take_what_was_played_for_them() {
    let (dir, mut p, sections) = two_sections("punch");
    let lead = beats(1.0);
    let old = [
        (0.0, 1.0, 50),
        (3.0, 1.0, 51),
        (4.0, 1.0, 52),
        (7.0, 1.0, 53),
    ];
    p.record_keys("Old", &pass(0.0, 8.0, &old), lead, ALL, WAIT)
        .expect("old");
    // Played along to from the start, for the second section only, whose first
    // note came early. The one held over is struck again; the short one is not.
    let early = 3.0 + 15.0 / 16.0;
    let played = [
        (1.0, 0.5, 70),
        (2.0, 4.0, 71),
        (3.5, 1.0, 72),
        (early, 1.0, 73),
        (6.0, 1.0, 74),
    ];
    let chorus = Stretch {
        from: beats(4.0),
        to: beats(8.0),
    };
    p.record_keys("New", &pass(0.0, 8.0, &played), lead, chorus, WAIT)
        .expect("new");
    assert_eq!(
        sounding(p.song(), sections),
        [
            (0.0, 1.0, 50),
            (3.0, 1.0, 51),
            (early, 1.0, 73),
            (4.0, 2.0, 71),
            (6.0, 1.0, 74),
        ]
    );
    // The early one goes with the section it was meant for.
    let new = p.song().note_clips.last().expect("a clip");
    assert_eq!(new.at, Position::in_section(sections[1], -PPQ / 16));

    // The first section anew: the early note after it is not its own.
    let verse = Stretch {
        from: 0,
        to: beats(4.0),
    };
    let again = [(-0.05, 1.0, 80), (early, 1.0, 81)];
    p.record_keys("Verse", &pass(0.0, 6.0, &again), lead, verse, WAIT)
        .expect("verse");
    let all = sounding(p.song(), sections);
    let keys: Vec<u8> = all.iter().map(|n| n.2).collect();
    assert_eq!(keys, [80, 73, 71, 74]);
    assert_eq!(all[0].0, 0.0, "nothing is before the song");
    // Stopped before the bars it was for.
    let late = p.record_keys("Late", &pass(0.0, 3.0, &played), lead, chorus, WAIT);
    assert!(late.is_err());
    let _ = std::fs::remove_dir_all(dir);
}
