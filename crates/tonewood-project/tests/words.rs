//! Words and chords typed as text.

mod common;

use common::*;
use tonewood_project::words::{phrases, text, transposed};
use tonewood_project::{Id, Op, Project, ProjectError, PPQ};

const BAR: i64 = 4 * PPQ;

fn song(t: &Temp, bars: i64) -> (Project, Id) {
    let mut p = Project::create(t.song(), "x").expect("create");
    let arrangement = p.song().header.active_arrangement;
    let verse = one(
        &mut p,
        Op::AddSection {
            arrangement,
            index: 0,
            name: "Verse".into(),
            length_ticks: bars * BAR,
            time_signature: None,
        },
    );
    (p, verse)
}

/// Each phrase as beats from the start of the section, chords and words.
fn laid(p: &Project, section: Id) -> Vec<Vec<(f64, String, String)>> {
    let beat = |tick: i64| tick as f64 / PPQ as f64;
    let rows = phrases(p.song(), section).into_iter().map(|row| {
        let cells = row.into_iter();
        let cells = cells.map(|c| (beat(c.tick), c.chord.unwrap_or_default(), c.words));
        cells.collect()
    });
    rows.collect()
}

fn cells(row: &[(f64, &str, &str)]) -> Vec<(f64, String, String)> {
    let cells = row.iter();
    cells
        .map(|&(b, c, w)| (b, c.to_string(), w.to_string()))
        .collect()
}

#[test]
fn chords_are_spread_over_the_bars_of_their_line() {
    let t = Temp::new("spread");
    let (mut p, verse) = song(&t, 8);
    let typed = "[G]We left the [Em7]porchlight [C]burning [D]low,\nand [g]went";
    p.set_words("Words", verse, typed).expect("set");
    assert_eq!(
        laid(&p, verse),
        [
            cells(&[
                (0.0, "G", "We left the"),
                (4.0, "Em7", "porchlight"),
                (8.0, "C", "burning"),
                (12.0, "D", "low,"),
            ]),
            cells(&[(15.0, "", "and"), (16.0, "G", "went")]),
        ]
    );
    assert_eq!(text(p.song(), verse), typed.replace("[g]", "[G]"));
    // Read back unchanged it is no edit.
    let steps = p.undo_steps();
    p.set_words("Words", verse, &text(p.song(), verse))
        .expect("same");
    assert_eq!(p.undo_steps(), steps);
}

#[test]
fn bar_lines_and_dots_say_exactly_when() {
    let t = Temp::new("exact");
    let (mut p, verse) = song(&t, 8);
    for typed in [
        "| [G]One | [C]two . . [D]three\n| [Em]Four | | [A] [B]",
        "And | [G]one | two [C]three\n[D]Four",
        "| |\n| [G] |",
        "[G] [C] [D] [G]\n[Em]Words",
        "No chords here\nand none here",
        "| [G]a [C]b [D]c [E]d [F]e",
        "",
    ] {
        p.set_words("Words", verse, typed).expect(typed);
        let shown = text(p.song(), verse);
        let first = laid(&p, verse);
        p.set_words("Words", verse, "[A]else").expect("else");
        p.set_words("Words", verse, &shown).expect(&shown);
        assert_eq!(laid(&p, verse), first, "{typed:?} shown as {shown:?}");
    }
    let typed = "| [G]One | [C]two . . [D]three";
    p.set_words("Words", verse, typed).expect("set");
    let row = cells(&[(0.0, "G", "One"), (4.0, "C", "two"), (7.0, "D", "three")]);
    assert_eq!(laid(&p, verse), [row]);
    assert_eq!(text(p.song(), verse), typed);
}

#[test]
fn a_chord_inside_a_word_goes_before_it() {
    let t = Temp::new("inside");
    let (mut p, verse) = song(&t, 4);
    p.set_words("Words", verse, "[C]Every re[G]members")
        .expect("set");
    assert_eq!(text(p.song(), verse), "[C]Every [G]remembers");
}

#[test]
fn what_cannot_be_is_refused_in_words() {
    let t = Temp::new("refused");
    let (mut p, verse) = song(&t, 2);
    for (typed, why) in [
        ("[H]Where", "from A to G"),
        ("[G Where", "no ] after it"),
        ("a\nb\nc", "these words need 3 bars, and Verse has 2"),
        ("| a | b | c", "need 3 bars"),
    ] {
        let Err(ProjectError::Invalid(text)) = p.set_words("Words", verse, typed) else {
            panic!("{typed:?} was taken");
        };
        assert!(text.contains(why), "{text}");
    }
    assert!(p.song().lines.is_empty());
}

#[test]
fn chords_are_kept_as_they_sound_whatever_the_capo() {
    let t = Temp::new("capo");
    let (mut p, verse) = song(&t, 4);
    p.apply("Capo", &[Op::SetCapo(2)]).expect("capo");
    p.set_words("Words", verse, "[G]One [D/F#]two [N.C.]three")
        .expect("set");
    let mut sounds: Vec<_> = p
        .song()
        .lines
        .iter()
        .filter(|l| l.kind == "chord")
        .collect();
    sounds.sort_by_key(|l| l.at.tick);
    let sounds: Vec<&str> = sounds.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(sounds, ["A", "E/Ab", "N.C."]);
    assert_eq!(text(p.song(), verse), "[G]One [D/F#]two [N.C.]three");
    p.apply("Capo", &[Op::SetCapo(0)]).expect("capo");
    assert_eq!(text(p.song(), verse), "[A]One [E/Ab]two [N.C.]three");
    for by in -12..=12 {
        for chord in ["C#m7b5", "Eb", "G/B", "F#sus4", "Bb13", "é", ""] {
            assert_eq!(transposed(&transposed(chord, by), -by), chord);
        }
    }
}

/// Whatever is typed is refused or can be read back as it was laid out.
#[test]
fn any_text_reads_back_the_same() {
    let t = Temp::new("random");
    let (mut p, verse) = song(&t, 8);
    let mut rng = Rng(4711);
    let bits = [
        "[G]", "[Am7]", "[]", "|", ".", " ", " ", "word", "é", "\n", "\n", "[", "]", ",",
    ];
    let mut taken = 0;
    for _ in 0..3000 {
        let typed: String = (0..rng.below(16)).filter_map(|_| rng.pick(&bits)).collect();
        if p.set_words("Words", verse, &typed).is_err() {
            continue;
        }
        taken += 1;
        let first = laid(&p, verse);
        let shown = text(p.song(), verse);
        p.set_words("Words", verse, "[A]else").expect("else");
        p.set_words("Words", verse, &shown)
            .unwrap_or_else(|e| panic!("{typed:?} {shown:?} {e}"));
        assert_eq!(laid(&p, verse), first, "{typed:?} shown as {shown:?}");
    }
    assert!(taken > 1000, "{taken}");
}
