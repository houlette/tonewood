//! The words and chords of a section as text, one phrase a line, each chord in
//! brackets before the word it changes on:
//!
//! ```text
//! [G]We left the [Em7]porchlight
//! | [C]Hold the | [D]lantern steady
//! ```
//!
//! A line with `|` says where its bars begin; the others share the bars that
//! are left, up to four each, with their chords spread evenly over the beats.
//! Words before the first chord are a pickup, sung in the beat before it.
//!
//! In the song each piece of a phrase is a lyric at the tick it begins on. A
//! piece that goes on with a phrase begins with a space, and one that begins a
//! phrase does not, even if it has no words at all. So all lyrics of a phrase
//! put together are its words.

use crate::model::{Id, Line, Position, Section, Song, PPQ};
use crate::ops::Op;

/// Most bars that a phrase takes by itself.
const BARS: usize = 4;

/// Some words, and the chord that sounds from their start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// Ticks from the start of the section.
    pub tick: i64,
    pub chord: Option<String>,
    pub words: String,
}

/// Chords by the roots they are written with; the first name is given out.
const ROOTS: [&[&str]; 12] = [
    &["C", "B#"],
    &["C#", "Db"],
    &["D"],
    &["Eb", "D#"],
    &["E", "Fb"],
    &["F", "E#"],
    &["F#", "Gb"],
    &["G"],
    &["Ab", "G#"],
    &["A"],
    &["Bb", "A#"],
    &["B", "Cb"],
];

/// A chord symbol `by` semitones up. What has no root is left as it is.
pub fn transposed(chord: &str, by: i32) -> String {
    if by.rem_euclid(12) == 0 {
        return chord.to_string();
    }
    let moved = |part: &str| {
        let accidental = part[1.min(part.len())..].starts_with(['#', 'b']);
        let (root, rest) = part.split_at_checked(if accidental { 2 } else { 1 })?;
        let from = ROOTS.iter().position(|names| names.contains(&root))?;
        let to = (from as i32 + by).rem_euclid(12) as usize;
        Some(format!("{}{rest}", ROOTS[to][0]))
    };
    let parts = chord.split('/');
    let parts = parts.map(|part| {
        let plain = part.is_char_boundary(1.min(part.len()));
        let moved = if plain { moved(part) } else { None };
        moved.unwrap_or_else(|| part.to_string())
    });
    parts.collect::<Vec<_>>().join("/")
}

/// The bars of a section: the ticks of the beats of each, and of its end.
struct Bars(Vec<Vec<i64>>);

impl Bars {
    fn new(song: &Song, section: &Section) -> Self {
        let first = section.time_signature.as_ref();
        let first = first.unwrap_or(&song.header.time_signature);
        let mut signature = (first.beats, first.unit);
        let mut changes = section.signatures.iter().peekable();
        let (mut bars, mut tick) = (Vec::new(), 0);
        while tick < section.length_ticks {
            while let Some(next) = changes.next_if(|c| c.tick <= tick) {
                signature = (next.beats, next.unit);
            }
            let beat = (PPQ * 4 / i64::from(signature.1.max(1))).max(1);
            let beats = i64::from(signature.0.max(1));
            bars.push((0..=beats).map(|i| tick + i * beat).collect());
            tick += beats * beat;
        }
        Self(bars)
    }

    fn start(&self, bar: usize) -> i64 {
        match self.0.get(bar) {
            Some(bar) => bar[0],
            None => self.0.last().map_or(0, |bar| bar[bar.len() - 1]),
        }
    }

    /// The bar that `tick` is in.
    fn at(&self, tick: i64) -> usize {
        self.0.iter().rposition(|bar| bar[0] <= tick).unwrap_or(0)
    }

    /// Where `count` things go in `bars` bars from bar `first` on: on beats
    /// while there are enough of them.
    fn spread(&self, first: usize, bars: usize, count: usize) -> Vec<i64> {
        let bars = &self.0[first..first + bars];
        let beats: Vec<i64> = bars
            .iter()
            .flat_map(|bar| &bar[..bar.len() - 1])
            .copied()
            .collect();
        let start = beats[0];
        let length = self.start(first + bars.len()) - start;
        (0..count)
            .map(|i| {
                if count <= beats.len() {
                    beats[i * beats.len() / count]
                } else {
                    start + length * i as i64 / count as i64
                }
            })
            .collect()
    }
}

/// A chord and the words after it, before it is known when they are sung.
#[derive(Debug, Default)]
struct Slot {
    chord: Option<String>,
    words: String,
    /// A dot, where nothing changes.
    rest: bool,
}

impl Slot {
    fn is_empty(&self) -> bool {
        self.chord.is_none() && self.words.is_empty()
    }
}

fn chord(typed: &str, capo: i32) -> Result<Option<String>, String> {
    let typed = typed.trim();
    let mut letters = typed.chars();
    let Some(first) = letters.next() else {
        return Ok(None);
    };
    let first = first.to_ascii_uppercase();
    if !matches!(first, 'A'..='G' | 'N') {
        return Err(format!(
            "[{typed}] is not a chord: chords start with a letter from A to G"
        ));
    }
    let shape = format!("{first}{}", letters.as_str());
    Ok(Some(transposed(&shape, capo)))
}

/// The chords and words in a line, or in a bar of one.
fn slots(text: &str, capo: i32) -> Result<Vec<Slot>, String> {
    let mut slots = vec![Slot::default()];
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let (words, tail) = rest.split_at(open);
        let close = tail.find(']').ok_or("a [ has no ] after it")?;
        // A chord inside a word goes to the start of it.
        let split = words.rfind(char::is_whitespace);
        let split = split.map_or(0, |i| {
            i + words[i..].chars().next().map_or(0, char::len_utf8)
        });
        let (whole, cut) = match words.split_at(split) {
            (_, ".") => (words, ""),
            parts => parts,
        };
        add(&mut slots, whole);
        slots.push(Slot {
            chord: chord(&tail[1..close], capo)?,
            words: cut.to_string(),
            rest: false,
        });
        rest = &tail[close + 1..];
    }
    add(&mut slots, rest);
    for slot in &mut slots {
        slot.words = slot.words.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    if slots[0].chord.is_none() && slots[0].words.is_empty() {
        slots.remove(0);
    }
    Ok(slots)
}

/// Adds words to the last slot, and a slot for each dot among them.
fn add(slots: &mut Vec<Slot>, words: &str) {
    for (i, word) in words.split_inclusive(char::is_whitespace).enumerate() {
        let dot = word.trim() == "." && (i > 0 || slots.last().is_some_and(|s| s.words.is_empty()));
        if dot {
            slots.push(Slot {
                rest: true,
                ..Slot::default()
            });
        } else if let Some(slot) = slots.last_mut() {
            slot.words.push_str(word);
        }
    }
}

/// What a line of the text says, before it has a place.
struct Row {
    pickup: String,
    /// One for all of it if it has no bar lines.
    bars: Vec<Vec<Slot>>,
    marked: bool,
}

fn row(text: &str, capo: i32) -> Result<Row, String> {
    let mut parts: Vec<&str> = text.split('|').collect();
    let marked = parts.len() > 1;
    if marked && parts.last().is_some_and(|p| p.trim().is_empty()) && parts.len() > 2 {
        parts.pop();
    }
    let mut bars = Vec::new();
    for part in parts {
        bars.push(slots(part, capo)?);
    }
    let mut pickup = String::new();
    let first = &mut bars[0];
    let later = first.iter().skip(1).any(|s| s.chord.is_some());
    let opens = first.first().is_some_and(|s| s.chord.is_none() && !s.rest);
    let alone = first.iter().all(|s| s.chord.is_none());
    if opens && (later || (marked && alone)) {
        pickup = std::mem::take(&mut first.remove(0).words);
    }
    if marked && bars[0].is_empty() {
        bars.remove(0);
    }
    Ok(Row {
        pickup,
        bars,
        marked,
    })
}

fn plural(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

/// Where everything in the text goes.
fn lay(bars: &Bars, name: &str, text: &str, capo: i32) -> Result<Vec<Vec<Cell>>, String> {
    let lines = text.lines().filter(|l| !l.trim().is_empty());
    let rows = lines
        .map(|line| row(line, capo))
        .collect::<Result<Vec<_>, _>>()?;
    let marked: usize = rows.iter().filter(|r| r.marked).map(|r| r.bars.len()).sum();
    let free = rows.iter().filter(|r| !r.marked).count();
    let all = bars.0.len();
    if marked + free > all {
        return Err(format!(
            "these words need {}, and {name} has {all}",
            plural(marked + free, "bar")
        ));
    }
    let each = (all - marked).checked_div(free).unwrap_or(0).min(BARS);

    let mut laid: Vec<Vec<Cell>> = Vec::new();
    let mut bar = 0;
    for row in rows {
        let start = bars.start(bar);
        let mut cells = Vec::new();
        if !row.pickup.is_empty() {
            let first = &bars.0[bar.min(all - 1)];
            let early = start - (first[1] - first[0]).min(PPQ);
            let last = laid.last().and_then(|r| r.last()).map(|c| c.tick);
            // After whatever the line before it ends with.
            let tick = match last {
                Some(last) if last >= early => last + (start - last + 1) / 2,
                _ => early,
            };
            cells.push(Cell {
                tick,
                chord: None,
                words: row.pickup,
            });
        }
        let length = if row.marked { 1 } else { each };
        // It begins there even if nothing does.
        let begins = |slots: &Vec<Slot>| slots.first().is_some_and(|s| !s.is_empty());
        if !row.bars.first().is_some_and(begins) {
            cells.push(Cell {
                tick: start,
                chord: None,
                words: String::new(),
            });
        }
        for slots in row.bars {
            let ticks = bars.spread(bar, length, slots.len());
            let said = slots.into_iter().zip(ticks);
            for (slot, tick) in said.filter(|(slot, _)| !slot.is_empty()) {
                cells.push(Cell {
                    tick,
                    chord: slot.chord,
                    words: slot.words,
                });
            }
            bar += length;
        }
        laid.push(cells);
    }
    Ok(laid)
}

fn section(song: &Song, id: Id) -> Result<&Section, String> {
    song.section(id).ok_or_else(|| format!("no section {id}"))
}

fn capo(song: &Song) -> i32 {
    song.header.capo.unwrap_or(0) as i32
}

/// The phrases of a section, with the chords as they are fingered with the
/// song's capo.
pub fn phrases(song: &Song, section: Id) -> Vec<Vec<Cell>> {
    let mut lines: Vec<&Line> = song
        .lines
        .iter()
        .filter(|l| l.at.section == Some(section))
        .collect();
    lines.sort_by_key(|l| (l.at.tick, l.kind != "lyric"));
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    for line in lines {
        let is_chord = line.kind == "chord";
        if rows.is_empty() || !is_chord && !line.text.starts_with(' ') {
            rows.push(Vec::new());
        }
        let Some(row) = rows.last_mut() else { continue };
        let chord = is_chord.then(|| transposed(&line.text, -capo(song)));
        match row.last_mut() {
            Some(cell) if is_chord && cell.tick == line.at.tick && cell.chord.is_none() => {
                cell.chord = chord;
            }
            _ => row.push(Cell {
                tick: line.at.tick,
                chord,
                words: if is_chord {
                    String::new()
                } else {
                    line.text.trim().to_string()
                },
            }),
        }
    }
    rows
}

/// The words and chords of a section as text; see the module.
pub fn text(song: &Song, id: Id) -> String {
    let Ok(section) = section(song, id) else {
        return String::new();
    };
    let rows = phrases(song, id);
    let bars = Bars::new(song, section);
    let shown = |cell: &Cell, first: bool| match &cell.chord {
        Some(chord) => format!("[{chord}]{}", cell.words),
        None if first => cell.words.clone(),
        None => format!("[]{}", cell.words),
    };
    let plain: Vec<String> = rows
        .iter()
        .map(|row| {
            let cells = row.iter().enumerate();
            let cells =
                cells.map(|(i, c)| shown(c, i == 0 && (!c.words.is_empty() || row.len() == 1)));
            cells.collect::<Vec<_>>().join(" ")
        })
        .collect();
    let plain = plain.join("\n");
    if lay(&bars, "", &plain, 0).is_ok_and(|laid| laid == rows) {
        return plain;
    }

    // With bar lines, and dots where the beats need them.
    let is_pickup = |row: &[Cell]| {
        let [first, second, ..] = row else {
            return false;
        };
        let line = bars.start(bars.at(second.tick));
        let own_bar = first.tick >= 0 && bars.start(bars.at(first.tick)) == first.tick;
        first.chord.is_none() && !first.words.is_empty() && second.tick == line && !own_bar
    };
    let starts: Vec<usize> = rows
        .iter()
        .map(|row| bars.at(row[usize::from(is_pickup(row))].tick))
        .collect();
    let mut out = Vec::new();
    if let Some(&first) = starts.first().filter(|&&s| s > 0) {
        out.push("| ".repeat(first) + "|");
    }
    for (i, row) in rows.iter().enumerate() {
        let from = usize::from(is_pickup(row));
        let mut line = row[..from]
            .iter()
            .map(|c| c.words.as_str())
            .collect::<String>();
        let last = row.last().map_or(starts[i], |c| bars.at(c.tick));
        let next = starts.get(i + 1).copied().unwrap_or(last + 1);
        for bar in starts[i]..next.max(last + 1) {
            let here: Vec<&Cell> = row[from..]
                .iter()
                .filter(|c| bars.at(c.tick) == bar)
                .collect();
            let ticks: Vec<i64> = here.iter().map(|c| c.tick).collect();
            // The fewest parts of the bar that have them all in the right place.
            let grids = (here.len()..=32).filter(|_| bar < bars.0.len());
            let grid = grids
                .map(|n| bars.spread(bar, 1, n))
                .find(|grid| ticks.iter().all(|t| grid.contains(t)))
                .unwrap_or(ticks);
            let alone = here.len() == 1 && grid.len() == 1;
            let parts = grid.iter().enumerate().map(|(i, tick)| {
                let cell = here.iter().find(|c| c.tick == *tick);
                cell.map_or(".".into(), |c| {
                    shown(c, i == 0 && (alone || !c.words.is_empty()))
                })
            });
            let shown_here: Vec<String> = parts.collect();
            line += &format!(" | {}", shown_here.join(" "));
        }
        if line.ends_with("| ") {
            line.push('|');
        }
        out.push(line.trim().to_string());
    }
    out.join("\n")
}

/// The edits that replace the words and chords of a section by `text`.
pub(crate) fn set(song: &Song, id: Id, new: &str) -> Result<Vec<Op>, String> {
    let section = section(song, id)?;
    if new.trim() == text(song, id).trim() {
        return Ok(Vec::new());
    }
    let laid = lay(&Bars::new(song, section), &section.name, new, capo(song))?;
    let old = song.lines.iter().filter(|l| l.at.section == Some(id));
    let mut edits: Vec<Op> = old.map(|l| Op::RemoveLine { line: l.id }).collect();
    for row in laid {
        for (i, cell) in row.into_iter().enumerate() {
            let mut add = |kind: &str, text: String| {
                edits.push(Op::AddLine {
                    kind: kind.to_string(),
                    at: Position::in_section(id, cell.tick),
                    text,
                });
            };
            if i == 0 {
                add("lyric", cell.words);
            } else if !cell.words.is_empty() || cell.chord.is_none() {
                add("lyric", format!(" {}", cell.words));
            }
            if let Some(chord) = cell.chord {
                add("chord", chord);
            }
        }
    }
    Ok(edits)
}
