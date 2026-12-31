//! `daw-cli project instrument` and `daw-cli project notes`: what plays the
//! notes of a song's parts and lanes, and the notes.
//!
//! Settings are given and shown as they are in the song file, in the units of
//! `docs/SONGPROJ_FORMAT.md`. Times are in quarter notes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tonewood_project::effects::{Range, Settings};
use tonewood_project::model::{ControlChange, Note, NoteClip, SUSTAIN_PEDAL};
use tonewood_project::{
    inspect, Id, InstrumentKind, Op, Position, Project, ProjectError, Song, PPQ,
};

use crate::effects_cmd::{describe, find_owner, setting, settings_line};
use crate::note_list;

const WAIT: Duration = Duration::from_secs(60);

/// `Part, Lane`.
fn place(song: &Song, part: Id, lane: Option<Id>) -> Option<String> {
    let part = song.part(part)?;
    let Some(lane) = lane else {
        return Some(part.name.clone());
    };
    let lane = part.lanes.iter().find(|l| l.id == lane)?;
    Some(format!("{}, {}", part.name, lane.name))
}

/// Every instrument of the song; false if there is none.
pub fn print_instruments(song: &Song) -> bool {
    let mut any = false;
    for (owner, instrument) in song.instruments() {
        any = true;
        let part = song.part_of(owner).map_or(owner, |p| p.id);
        let name = place(song, part, Some(owner).filter(|&o| o != part));
        let unknown = match instrument.known_kind() {
            Ok(_) => "",
            Err(_) => ", which this version does not have",
        };
        println!(
            "  Instrument of {}: {}{unknown}",
            name.unwrap_or_default(),
            instrument.kind
        );
        println!("    {}", settings_line(&instrument.settings));
    }
    any
}

fn key_name(key: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!(
        "{}{}",
        NAMES[usize::from(key % 12)],
        i32::from(key / 12) - 1
    )
}

fn quarters(ticks: i64) -> f64 {
    ticks as f64 / PPQ as f64
}

fn line(song: &Song, clip: &NoteClip) -> String {
    let owner = place(song, clip.part, clip.lane);
    let owner = owner.unwrap_or_else(|| "a part or lane that is gone".to_string());
    let from = match clip.at.section {
        None => "the start".to_string(),
        Some(id) => song
            .section(id)
            .map_or("a section that is gone".to_string(), |s| s.name.clone()),
    };
    let keys = clip.notes.iter().map(|n| n.key);
    let range = keys.clone().min().zip(keys.max());
    let range = range.map_or(String::new(), |(low, high)| {
        format!(" from {} to {}", key_name(low), key_name(high))
    });
    let controls = match clip.controls.len() {
        0 => String::new(),
        n => format!(", {n} control change(s)"),
    };
    format!(
        "Notes on {owner} (id {}): {} quarter(s) after {from}, {} long, {} note(s){range}{controls}",
        clip.id,
        quarters(clip.at.tick),
        quarters(clip.length_ticks),
        clip.notes.len()
    )
}

/// Every note clip of the song; false if there is none.
pub fn print_notes(song: &Song) -> bool {
    for clip in &song.note_clips {
        println!("  {}", line(song, clip));
    }
    !song.note_clips.is_empty()
}

fn print_kinds() {
    for kind in InstrumentKind::ALL {
        println!("{}", kind.name());
        if !kind.presets().is_empty() {
            println!("  presets: {}", kind.presets().join(", "));
        }
        for param in kind.params() {
            println!("  {:<30} {}", param.name, describe(param));
        }
    }
    println!(
        "Numbers are whole; those without a unit in their name are in thousandths. A preset, and \
         the reed model, start with other values of their own."
    );
}

fn failed(path: &Path) -> impl Fn(ProjectError) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

fn song_path(given: Option<String>) -> Result<PathBuf, String> {
    let path = given.filter(|p| !p.starts_with('-'));
    path.map(PathBuf::from)
        .ok_or_else(|| "missing the path of a .songproj".to_string())
}

/// As [`setting`], but the positions of drawbars and paths are text, whatever
/// they look like. A path may be from here on.
fn instrument_setting(text: &str) -> Result<(String, serde_json::Value), String> {
    let (name, value) = setting(text)?;
    let mut params = InstrumentKind::ALL.iter().flat_map(|k| k.params());
    let given = text.split_once('=').map_or("", |(_, given)| given);
    let value = match params.find(|p| p.name == name).map(|p| p.range) {
        Some(Range::Drawbars(..)) => given.into(),
        Some(Range::Path) if given.is_empty() => given.into(),
        Some(Range::Path) => {
            let path = Path::new(given).canonicalize();
            let path = path.map_err(|e| format!("{given}: {e}"))?;
            let path = path.to_str().ok_or(format!("{given} is not in UTF-8"))?;
            path.into()
        }
        _ => value,
    };
    Ok((name, value))
}

pub fn run_instrument_cmd(args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut args = args.peekable();
    if args.peek().map(String::as_str) == Some("--kinds") {
        print_kinds();
        return Ok(());
    }
    let path = song_path(args.next())?;
    let failed = failed(&path);
    let Some(action) = args.next() else {
        if !print_instruments(&inspect(&path).map_err(failed)?.document.song) {
            println!("  No instruments");
        }
        return Ok(());
    };
    if !["set", "change", "remove"].contains(&action.as_str()) {
        return Err("instrument needs set, change, remove".to_string());
    }
    let new = action == "set";
    let (mut part, mut lane, mut kind, mut preset) = (None, None, None, None);
    let mut settings = Settings::new();
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("missing value for {flag}"));
        match flag.as_str() {
            "--part" => part = Some(value()?),
            "--lane" => lane = Some(value()?),
            "--kind" if new => {
                let name = value()?;
                let found = InstrumentKind::from_name(&name);
                kind = Some(found.ok_or_else(|| {
                    let names = InstrumentKind::ALL.map(InstrumentKind::name).join(", ");
                    format!("no instrument {name:?}; there are {names}")
                })?);
            }
            "--preset" if new => preset = Some(value()?),
            "--set" if action != "remove" => {
                let (name, value) = instrument_setting(&value()?)?;
                settings.insert(name, value);
            }
            _ => return Err(format!("unexpected argument '{flag}'")),
        }
    }

    let mut project = Project::open(&path).map_err(&failed)?;
    let part = part.ok_or("missing --part")?;
    let owner = find_owner(project.song(), &part, lane.as_deref())?;
    let (label, op) = match action.as_str() {
        "set" => (
            "Instrument set",
            Op::SetInstrument {
                owner,
                kind: kind.ok_or("missing --kind")?,
                preset,
                settings,
            },
        ),
        "change" if settings.is_empty() => return Err("nothing to change".to_string()),
        "change" => (
            "Instrument changed",
            Op::ChangeInstrument { owner, settings },
        ),
        _ => ("Instrument removed", Op::RemoveInstrument { owner }),
    };
    project.apply(label, &[op]).map_err(&failed)?;
    println!("{label}");
    print_instruments(project.song());
    project.close(WAIT).map_err(failed)
}

/// What `notes add` was given.
struct Score {
    part: Option<String>,
    lane: Option<String>,
    section: Option<String>,
    at: f64,
    length: Option<f64>,
    velocity: u8,
    notes: Vec<note_list::Note>,
    chords: Vec<Vec<u8>>,
    chord_length: f64,
    pedal: Vec<[f64; 2]>,
}

fn ticks(quarters: f64) -> i64 {
    (quarters * PPQ as f64).round() as i64
}

impl Score {
    fn op(self, song: &Song) -> Result<Op, String> {
        let part = self.part.as_deref().ok_or("missing --part")?;
        let part_id = find_owner(song, part, None)?;
        let lane = self.lane.as_deref();
        let lane = lane.map(|lane| find_owner(song, part, Some(lane)));
        let section = self.section.as_deref().map(|name| {
            let mut all = song.sections.iter();
            let found = all.find(|s| s.name.eq_ignore_ascii_case(name));
            found
                .map(|s| s.id)
                .ok_or_else(|| format!("no section {name:?}"))
        });
        if self.notes.is_empty() && self.chords.is_empty() {
            return Err("give --notes or --chords".to_string());
        }
        // A note without a length is held for a quarter, a chord nearly until
        // the next.
        let given = self.notes.iter().map(|n| {
            let velocity = n.velocity.unwrap_or(self.velocity);
            (n.start, n.length.unwrap_or(1.0), n.key, velocity)
        });
        let chords = (0..).zip(&self.chords).flat_map(|(i, chord)| {
            let start = f64::from(i) * self.chord_length;
            let length = 0.95 * self.chord_length;
            chord.iter().map(move |&key| (start, length, key))
        });
        let chords = chords.map(|(start, length, key)| (start, length, key, self.velocity));
        let notes: Vec<Note> = given
            .chain(chords)
            .map(|(start, length, key, velocity)| {
                Note::new(ticks(start), ticks(length).max(1), key, velocity)
            })
            .collect();
        let pedal = self.pedal.iter().flat_map(|&[down, up]| {
            [(down, 127), (up, 0)].map(|(at, to)| ControlChange::new(ticks(at), SUSTAIN_PEDAL, to))
        });
        let mut controls: Vec<ControlChange> = pedal.collect();
        controls.sort_by_key(|c| c.tick);
        // To the end of the last note or the pedal, in whole quarters.
        let ends = notes.iter().map(|n| n.tick + n.length_ticks);
        let end = ends.chain(controls.iter().map(|c| c.tick)).max();
        let whole = (end.unwrap_or(0) + PPQ - 1) / PPQ * PPQ;
        let tick = ticks(self.at);
        Ok(Op::AddNoteClip {
            part: part_id,
            lane: lane.transpose()?,
            at: match section.transpose()? {
                Some(section) => Position::in_section(section, tick),
                None => Position::in_song(tick),
            },
            length_ticks: self.length.map_or(whole, ticks).max(1),
            notes,
            controls,
        })
    }
}

pub fn run_notes_cmd(mut args: impl Iterator<Item = String>) -> Result<(), String> {
    let path = song_path(args.next())?;
    let failed = failed(&path);
    let Some(action) = args.next() else {
        if !print_notes(&inspect(&path).map_err(failed)?.document.song) {
            println!("  No notes");
        }
        return Ok(());
    };
    let add = action == "add";
    if !add && action != "remove" {
        return Err("notes needs add, remove".to_string());
    }
    let mut id: Option<Id> = None;
    let mut score = Score {
        part: None,
        lane: None,
        section: None,
        at: 0.0,
        length: None,
        velocity: 90,
        notes: Vec::new(),
        chords: Vec::new(),
        chord_length: 4.0,
        pedal: Vec::new(),
    };
    /// A long song.
    const MOST: f64 = 100_000.0;
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(format!("missing value for {flag}"))?;
        let number = |range| note_list::number(&flag, &value, range);
        match flag.as_str() {
            "--id" if !add => {
                let whole = value.parse();
                id = Some(whole.map_err(|_| "--id takes a whole number".to_string())?);
            }
            "--part" if add => score.part = Some(value),
            "--lane" if add => score.lane = Some(value),
            "--section" if add => score.section = Some(value),
            "--at" if add => score.at = number([-MOST, MOST])?,
            "--length" if add => score.length = Some(number([0.001, MOST])?),
            "--velocity" if add => score.velocity = note_list::velocity(&value)?,
            "--notes" if add => score.notes.extend(note_list::notes(&value)?),
            "--chords" if add => score.chords.extend(note_list::chords(&value)?),
            "--chord-length" if add => score.chord_length = number([0.01, 600.0])?,
            "--pedal" if add => score.pedal.extend(note_list::pedal(&value)?),
            _ => return Err(format!("unexpected argument '{flag}'")),
        }
    }
    let mut project = Project::open(&path).map_err(&failed)?;
    let (label, op) = if add {
        ("Notes added", score.op(project.song())?)
    } else {
        let note_clip = id.ok_or("missing --id")?;
        ("Notes removed", Op::RemoveNoteClip { note_clip })
    };
    project.apply(label, &[op]).map_err(&failed)?;
    println!("{label}");
    print_notes(project.song());
    project.close(WAIT).map_err(failed)
}
