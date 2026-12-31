//! P3.4 headless coverage of notes and instruments in songs: put in with the
//! edits the app will use, saved, reopened and rendered.

use std::path::{Path, PathBuf};

use tonewood_dsp::{
    ElectricPiano, KeyEvent, Manual, Organ, OrganEvent, OrganSettings, PianoKind, PianoSettings,
    RotarySpeaker, SampleRate, Synth, SynthPreset, SynthSettings, TimedKeyEvent, TimedOrganEvent,
};
use tonewood_kernel::{retrospective, BlockMidiEvent, MidiMessage, PortId, RetrospectiveConfig};
use tonewood_playback::{Player, PlayerAudio};
use tonewood_project::model::{ControlChange, Note, SUSTAIN_PEDAL};
use tonewood_project::{Id, InstrumentKind, Op, Position, Project, PPQ};

use crate::graph_checks::GraphCheck;
use crate::playback_checks::{add_clip, new_song, noise, open, render, saved, take};
use crate::project_checks::{ensure, run, text, Outcome};

const RATE: SampleRate = SampleRate::Hz48000;
/// Frames per tick at 120 beats per minute.
const TICK: usize = 25;
/// Where the notes start.
const AT: usize = 960 * TICK;

/// Tick, length, key and velocity: a phrase, a rest and another note.
const NOTES: [(i64, i64, u8, u8); 4] = [
    (0, 960, 60, 100),
    (333, 1200, 64, 60),
    (700, 300, 67, 110),
    (4800, 480, 55, 80),
];

fn add_notes(part: Id) -> Op {
    let notes = NOTES.iter();
    Op::AddNoteClip {
        part,
        lane: None,
        at: Position::in_song(PPQ),
        length_ticks: 6 * PPQ,
        notes: notes
            .map(|&(tick, length, key, velocity)| Note::new(tick, length, key, velocity))
            .collect(),
        controls: Vec::new(),
    }
}

/// The three instruments, on a part each.
fn band(dir: &Path) -> Result<(Project, PathBuf, [Id; 3]), String> {
    let (mut p, bundle) = new_song(dir)?;
    let parts = [0, 1, 2].map(|i| p.song().parts[i].id);
    let instruments = [0, 1, 2].map(|i| Op::SetInstrument {
        owner: parts[i],
        kind: InstrumentKind::ALL[i],
        preset: None,
        settings: Default::default(),
    });
    p.apply("Instruments", &instruments).map_err(text)?;
    Ok((p, bundle, parts))
}

/// What the processor of `kind` makes of the first phrase, from its first
/// frame on, and how many frames late it is.
fn bare(kind: InstrumentKind, frames: usize) -> ([Vec<f32>; 2], usize) {
    let mut asked: Vec<(usize, u8, u8)> = Vec::new();
    for &(tick, length, key, velocity) in &NOTES[..3] {
        asked.push((tick as usize * TICK, key, velocity));
        asked.push(((tick + length) as usize * TICK, key, 0));
    }
    asked.sort_by_key(|a| a.0);
    let keys = asked.iter().map(|&(offset, key, velocity)| TimedKeyEvent {
        offset: offset as u32,
        event: KeyEvent::NoteOn { key, velocity },
    });
    let keys: Vec<_> = keys.collect();
    let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
    let late = match kind {
        InstrumentKind::Organ => {
            let manual = Manual::Upper;
            let events = asked
                .iter()
                .map(|&(offset, key, velocity)| TimedOrganEvent {
                    offset: offset as u32,
                    event: match velocity {
                        0 => OrganEvent::NoteOff { manual, key },
                        _ => OrganEvent::NoteOn { manual, key },
                    },
                });
            let events: Vec<_> = events.collect();
            let mut organ = Organ::new(RATE, OrganSettings::default());
            organ.process(&mut left, &mut right, &events);
            RotarySpeaker::new(RATE).process(&mut left, &mut right);
            organ.latency_frames()
        }
        InstrumentKind::ElectricPiano => {
            let mut piano = ElectricPiano::new(RATE, PianoSettings::of(PianoKind::Tine));
            piano.process(&mut left, &mut right, &keys);
            piano.latency_frames()
        }
        InstrumentKind::Synth => {
            let mut settings = SynthSettings::of(SynthPreset::Saw);
            // Two thirds, to the last digit a song keeps.
            for oscillator in &mut settings.oscillators {
                oscillator.position = 0.667;
            }
            Synth::new(RATE, settings).process(&mut left, &mut right, &keys);
            0
        }
    };
    ([left, right], late)
}

fn check_processors(dir: &Path) -> Outcome {
    let frames = 45_000;
    for (i, kind) in InstrumentKind::ALL.into_iter().enumerate() {
        let dir = dir.join(kind.name());
        std::fs::create_dir_all(&dir).map_err(text)?;
        let (mut p, bundle, parts) = band(&dir)?;
        p.apply("Notes", &[add_notes(parts[i])]).map_err(text)?;
        let song = saved(p)?;
        let (mut player, mut half) = open(&bundle, &song, 0)?;
        ensure(player.notes().is_empty(), "something was left out")?;
        let got = render(&mut player, &mut half, 512)?;
        let (want, late) = bare(kind, frames + 100);
        for (got, want) in got.iter().zip(&want) {
            let before = got[..AT - late].iter().all(|&x| x == 0.0);
            ensure(before, &format!("{} is early", kind.name()))?;
            let same = got[AT..AT + frames] == want[late..late + frames];
            ensure(same, &format!("not the {} by itself", kind.name()))?;
        }
    }
    Ok(
        "organ, electric piano and synth from a saved song are bit for bit the \
        processors', each note on its frame"
            .into(),
    )
}

fn check_null(dir: &Path) -> Outcome {
    let (mut p, bundle, parts) = band(dir)?;
    let audio = [noise(1, 60_000), noise(2, 60_000)];
    let t = take(&mut p, "Take", &audio)?;
    let clip = add_clip(parts[0], t, Position::in_song(0), 60_000);
    p.apply("Clip", &[clip]).map_err(text)?;
    let rendered = |p: &Project| {
        let (mut player, mut half) = open(&bundle, p.song(), 0)?;
        render(&mut player, &mut half, 512)
    };
    let dry = rendered(&p)?;
    let clip = p.apply("Notes", &[add_notes(parts[0])]).map_err(text)?;
    let note_clip = clip.created[0];
    let both = rendered(&p)?;
    ensure(both[0].len() > dry[0].len(), "the last note is cut off")?;
    ensure(both[0][AT..60_000] != dry[0][AT..], "the notes are silent")?;
    // The organ is told this many frames early.
    let same = both[0][..AT - 31] == dry[0][..AT - 31];
    ensure(same, "the notes change what is before them")?;
    let owner = parts[0];
    p.apply("Out", &[Op::RemoveInstrument { owner }])
        .map_err(text)?;
    ensure(rendered(&p)? == dry, "notes without an instrument sound")?;
    p.undo().map_err(text)?;
    ensure(rendered(&p)? == both, "undo does not bring them back")?;
    p.apply("Out", &[Op::RemoveNoteClip { note_clip }])
        .map_err(text)?;
    ensure(rendered(&p)? == dry, "an instrument without notes sounds")?;
    Ok("an instrument without notes, or notes without one, leave the song bit for bit".into())
}

/// Everything at once, with a pedal.
fn all(dir: &Path) -> Result<(Project, PathBuf, Id), String> {
    let (mut p, bundle, parts) = band(dir)?;
    let made = p.apply("Notes", &parts.map(add_notes)).map_err(text)?;
    let note_clip = made.created[1];
    let pedal = |tick, value| ControlChange::new(tick, SUSTAIN_PEDAL, value);
    let clip = p.song().note_clip(note_clip).ok_or("no notes")?;
    let op = Op::SetNoteClip {
        note_clip,
        length_ticks: clip.length_ticks,
        notes: clip.notes.clone(),
        controls: vec![pedal(100, 127), pedal(1300, 0), pedal(1310, 127)],
    };
    p.apply("Pedal", &[op]).map_err(text)?;
    Ok((p, bundle, note_clip))
}

fn check_blocks(dir: &Path) -> Outcome {
    let (p, bundle, _) = all(dir)?;
    let (mut player, mut half) = open(&bundle, p.song(), 0)?;
    let want = render(&mut player, &mut half, 512)?;
    for (block, workers) in [(77, 0), (4096, 0), (512, 2)] {
        let (mut player, mut half) = open(&bundle, p.song(), workers)?;
        let got = render(&mut player, &mut half, block)?;
        ensure(got == want, "blocks or workers change it")?;
        let again = render(&mut player, &mut half, block)?;
        ensure(again == want, "a second render differs")?;
    }
    Ok("three instruments alike in blocks of 77, 512 and 4096, on workers and twice over".into())
}

/// `frames` from `from` on.
fn part_of(
    player: &mut Player,
    half: &mut PlayerAudio,
    [from, to]: [usize; 2],
) -> Result<[Vec<f32>; 2], String> {
    let mut out = [Vec::new(), Vec::new()];
    player.render(half, from as i64, to as i64, 512, |l, r| {
        out[0].extend_from_slice(l);
        out[1].extend_from_slice(r);
        Ok::<(), String>(())
    })?;
    Ok(out)
}

fn check_locate(dir: &Path) -> Outcome {
    let (p, bundle, _) = all(dir)?;
    let (mut player, mut half) = open(&bundle, p.song(), 0)?;
    let whole = render(&mut player, &mut half, 512)?;
    let end = whole[0].len();
    let mut places = 0;
    for from in (0..end - 4000).step_by(7919).rev() {
        let got = part_of(&mut player, &mut half, [from, from + 4000])?;
        for (got, whole) in got.iter().zip(&whole) {
            let same = got[..] == whole[from..from + 4000];
            ensure(same, &format!("from frame {from} it sounds different"))?;
        }
        places += 1;
    }
    Ok(format!(
        "playing from {places} places, held notes and pedal included, is bit for bit the whole"
    ))
}

fn check_live_edits(dir: &Path) -> Outcome {
    let (mut p, bundle, note_clip) = all(dir)?;
    let (mut player, mut half) = open(&bundle, p.song(), 0)?;
    half.play();
    let mut out = Vec::new();
    let mut edits = 0;
    let frames = AT + 4600 * TICK;
    while out.len() < frames {
        // The last note moves while the first ones sound.
        if out.len() >= AT && out.len() % 3840 == 0 && out.len() < frames - 8000 {
            let clip = p.song().note_clip(note_clip).ok_or("no notes")?;
            let mut notes = clip.notes.clone();
            notes[3].key = 40 + edits;
            let op = Op::SetNoteClip {
                note_clip,
                length_ticks: clip.length_ticks,
                notes,
                controls: clip.controls.clone(),
            };
            p.apply("Edit", &[op]).map_err(text)?;
            player.update(p.song()).map_err(text)?;
            edits += 1;
        }
        player.maintain();
        player.fill();
        let (mut left, mut right) = ([0.0_f32; 128], [0.0_f32; 128]);
        half.process(&mut [&mut left, &mut right], 128);
        out.extend(left);
    }
    ensure(half.underrun_frames() == 0, "it ran dry")?;
    let (mut player, mut half) = open(&bundle, p.song(), 0)?;
    let want = render(&mut player, &mut half, 512)?;
    ensure(
        out[AT..frames] == want[0][AT..frames],
        "an edit is heard before its place",
    )?;
    Ok(format!(
        "{edits} edits of a later note leave the sounding ones bit for bit"
    ))
}

/// Notes played to a song without recording, taken from what the engine keeps
/// and put into the song: the same as if they had been written there.
fn check_captured(dir: &Path) -> Outcome {
    const BLOCK: usize = 128;
    /// How late what is played to the song comes in.
    const LATE: u64 = 300;
    let (mut p, bundle, parts) = band(dir)?;
    let part = parts[1];
    let mut events: Vec<(usize, MidiMessage)> = Vec::new();
    let channel = 0;
    for (tick, length, key, velocity) in NOTES {
        let at = AT + tick as usize * TICK + LATE as usize;
        let on = MidiMessage::NoteOn {
            channel,
            key,
            velocity,
        };
        let off = MidiMessage::NoteOff {
            channel,
            key,
            velocity: 64,
        };
        events.extend([(at, on), (at + length as usize * TICK, off)]);
    }
    events.sort_by_key(|e| e.0);

    // The song starts after a second, and stops after four bars.
    let begins = 48_000;
    let (mut tap, kept) = retrospective(RetrospectiveConfig::new(RATE, 0));
    for start in (0..begins + 420_000).step_by(BLOCK) {
        let due = |frame: usize| (start..start + BLOCK).contains(&(begins + frame));
        let now: Vec<_> = events
            .iter()
            .filter(|e| due(e.0))
            .map(|&(frame, message)| BlockMidiEvent {
                offset: (begins + frame - start) as u32,
                port: PortId(0),
                message,
                reset: false,
            })
            .collect();
        let end = start + BLOCK;
        let playing = end > begins && end <= begins + 400_000;
        let moved = if playing { BLOCK.min(end - begins) } else { 0 };
        let position = start.saturating_sub(begins) as u64;
        tap.push(&[], &now, BLOCK, moved, position);
    }
    let played = kept.take(u64::MAX).played_notes().ok_or("nothing found")?;
    let position = played.position.ok_or("no place in the song")? as i64;
    p.place_notes(
        part,
        None,
        "Kept",
        RATE,
        position - LATE as i64,
        &played.performance,
    )
    .map_err(text)?;
    let rendered = |p: &Project| {
        let (mut player, mut half) = open(&bundle, p.song(), 0)?;
        render(&mut player, &mut half, 512)
    };
    let got = rendered(&p)?;
    p.undo().map_err(text)?;
    ensure(p.song().note_clips.is_empty(), "undo leaves notes")?;
    p.apply("Notes", &[add_notes(part)]).map_err(text)?;
    let want = rendered(&p)?;
    ensure(want[0].iter().any(|&x| x != 0.0), "the song is silent")?;
    ensure(got == want, "they do not sound as played")?;
    Ok(format!(
        "{} notes played along without recording lie in the song bit for bit as if written there",
        played.performance.notes.len()
    ))
}

pub fn run_notes_checks() -> Vec<GraphCheck> {
    vec![
        run("song_notes_are_the_processors", check_processors),
        run("song_notes_null", check_null),
        run("song_notes_block_and_repeat", check_blocks),
        run("song_notes_locate", check_locate),
        run("song_notes_live_edits", check_live_edits),
        run("song_notes_captured", check_captured),
    ]
}
