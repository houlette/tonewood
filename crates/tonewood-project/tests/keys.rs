//! What was played on a keyboard, put into a song.

use std::time::Duration;

use tonewood_dsp::SampleRate;
use tonewood_project::{Op, PlayedControl, PlayedKey, PlayedKeys, Position, Project, PPQ};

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
    assert_eq!(clip.at, Position::in_section(sections[1], PPQ));
    assert_eq!((clip.part, clip.length_ticks), (4, 2 * PPQ));
    let notes: Vec<_> = (clip.notes.iter())
        .map(|n| (n.tick, n.length_ticks, n.key, n.velocity))
        .collect();
    assert_eq!(
        notes,
        [(PPQ / 2, PPQ, 60, 90), (PPQ * 3 / 2, PPQ / 2, 67, 1)]
    );
    let control = &clip.controls[0];
    assert_eq!(
        (control.tick, control.controller, control.value),
        (PPQ, 64, 127)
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
