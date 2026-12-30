//! Reversible changes: what the journal and the undo history store. A change
//! records an object before and after, so replaying or undoing it does not
//! depend on what the operation that made it meant.

use serde::{Deserialize, Serialize};

use crate::model::*;

macro_rules! tables {
    ($($variant:ident($ty:ty) => $field:ident),+ $(,)?) => {
        /// One object of one of the song's lists.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub(crate) enum Row {
            $($variant(Box<$ty>)),+
        }

        impl Row {
            fn same_object(&self, other: &Row) -> bool {
                match (self, other) {
                    $((Row::$variant(a), Row::$variant(b)) => a.id == b.id,)+
                    _ => false,
                }
            }

            fn exchange(
                song: &mut Song,
                index: usize,
                before: Option<&Row>,
                after: Option<&Row>,
            ) -> Result<(), &'static str> {
                match before.or(after) {
                    $(Some(Row::$variant(_)) => {
                        let pick = |row: Option<&Row>| match row {
                            Some(Row::$variant(x)) => Ok(Some((**x).clone())),
                            None => Ok(None),
                            Some(_) => Err("a change mixes two kinds of object"),
                        };
                        exchange(&mut song.$field, index, pick(before)?, pick(after)?)
                    })+
                    None => Err("an empty change"),
                }
            }
        }

        /// The changes that turn `old` into `new`. Both keep their lists in
        /// insertion order: objects are only added at the end, removed, or
        /// replaced in place.
        pub(crate) fn diff(old: &Song, new: &Song) -> Vec<Change> {
            let mut out = Vec::new();
            if old.header != new.header {
                out.push(Change::Header {
                    before: Box::new(old.header.clone()),
                    after: Box::new(new.header.clone()),
                });
            }
            $({
                let mut current = old.$field.clone();
                let mut i = 0;
                while i < current.len() {
                    if new.$field.iter().any(|n| n.id == current[i].id) {
                        i += 1;
                    } else {
                        let gone = current.remove(i);
                        out.push(Change::Row {
                            index: i,
                            before: Some(Row::$variant(Box::new(gone))),
                            after: None,
                        });
                    }
                }
                for (i, n) in new.$field.iter().enumerate() {
                    match current.get(i) {
                        Some(c) if c == n => {}
                        Some(c) if c.id == n.id => out.push(Change::Row {
                            index: i,
                            before: Some(Row::$variant(Box::new(c.clone()))),
                            after: Some(Row::$variant(Box::new(n.clone()))),
                        }),
                        _ => {
                            out.push(Change::Row {
                                index: i,
                                before: None,
                                after: Some(Row::$variant(Box::new(n.clone()))),
                            });
                            current.insert(i, n.clone());
                        }
                    }
                }
            })+
            out
        }
    };
}

tables! {
    Part(Part) => parts,
    Section(Section) => sections,
    Arrangement(Arrangement) => arrangements,
    Take(Take) => takes,
    Clip(Clip) => clips,
    NoteClip(NoteClip) => note_clips,
    Line(Line) => lines,
    MixSnapshot(MixSnapshot) => mix_snapshots,
    SnapshotAssignment(SnapshotAssignment) => snapshot_assignments,
    Adjustment(Adjustment) => adjustments,
    Curve(Curve) => curves,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Change {
    Header {
        before: Box<Header>,
        after: Box<Header>,
    },
    Row {
        index: usize,
        before: Option<Row>,
        after: Option<Row>,
    },
}

fn exchange<T: PartialEq>(
    list: &mut Vec<T>,
    index: usize,
    before: Option<T>,
    after: Option<T>,
) -> Result<(), &'static str> {
    const STALE: &str = "a change does not match the song";
    if let Some(expected) = &before {
        if list.get(index) != Some(expected) {
            return Err(STALE);
        }
    }
    match (before, after) {
        (Some(_), Some(new)) => list[index] = new,
        (Some(_), None) => {
            list.remove(index);
        }
        (None, Some(new)) if index <= list.len() => list.insert(index, new),
        _ => return Err(STALE),
    }
    Ok(())
}

impl Change {
    /// The change that takes this one back.
    pub(crate) fn inverted(&self) -> Change {
        match self {
            Change::Header { before, after } => Change::Header {
                before: after.clone(),
                after: before.clone(),
            },
            Change::Row {
                index,
                before,
                after,
            } => Change::Row {
                index: *index,
                before: after.clone(),
                after: before.clone(),
            },
        }
    }

    /// Applies the change, failing if the song is not in the `before` state.
    fn apply(&self, song: &mut Song) -> Result<(), &'static str> {
        match self {
            Change::Header { before, after } => {
                if song.header != **before {
                    return Err("a change does not match the song");
                }
                song.header = (**after).clone();
                Ok(())
            }
            Change::Row {
                index,
                before,
                after,
            } => Row::exchange(song, *index, before.as_ref(), after.as_ref()),
        }
    }

    /// Folds `next` into this change if both just replace the same object.
    fn absorb(&mut self, next: &Change) -> bool {
        match (self, next) {
            (
                Change::Header { after, .. },
                Change::Header {
                    after: newer,
                    before,
                },
            ) if *after == *before => {
                *after = newer.clone();
                true
            }
            (
                Change::Row {
                    index,
                    after: Some(after),
                    ..
                },
                Change::Row {
                    index: i,
                    before: Some(before),
                    after: Some(newer),
                },
            ) if index == i && after.same_object(before) => {
                *after = newer.clone();
                true
            }
            _ => false,
        }
    }
}

/// Applies `changes` in order. On failure the song is left partly changed, so
/// callers work on a copy.
pub(crate) fn apply(song: &mut Song, changes: &[Change]) -> Result<(), &'static str> {
    changes.iter().try_for_each(|c| c.apply(song))
}

pub(crate) fn inverted(changes: &[Change]) -> Vec<Change> {
    changes.iter().rev().map(Change::inverted).collect()
}

/// Appends a later step's changes, keeping one change per object while a
/// control is dragged.
pub(crate) fn merge(into: &mut Vec<Change>, next: &[Change]) {
    for change in next {
        // Replacements commute, so look back to the last insertion or
        // removal, which may itself be the object being dragged.
        let mut absorbed = false;
        for earlier in into.iter_mut().rev() {
            absorbed = earlier.absorb(change);
            let shifts = matches!(
                earlier,
                Change::Row { before: None, .. } | Change::Row { after: None, .. }
            );
            if absorbed || shifts {
                break;
            }
        }
        if !absorbed {
            into.push(change.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edited(song: &Song, f: impl FnOnce(&mut Song)) -> Song {
        let mut new = song.clone();
        f(&mut new);
        new
    }

    #[test]
    fn a_diff_applies_and_inverts_exactly() {
        let old = Document::new("t").song;
        let new = edited(&old, |s| {
            s.header.title = "u".into();
            s.parts.remove(1);
            s.parts[3].pan = 4;
            s.parts.push(Part::new(99, "Banjo"));
        });
        let changes = diff(&old, &new);
        assert_eq!(changes.len(), 4);
        let mut song = old.clone();
        apply(&mut song, &changes).expect("apply");
        assert_eq!(song, new);
        apply(&mut song, &inverted(&changes)).expect("invert");
        assert_eq!(song, old);
        assert!(apply(&mut song, &inverted(&changes)).is_err(), "stale");
    }

    #[test]
    fn dragging_keeps_one_change_per_object() {
        let start = Document::new("t").song;
        let mut song = start.clone();
        let mut merged = Vec::new();
        // Creating an object and then dragging it, and another one.
        let first = edited(&song, |s| s.parts.push(Part::new(99, "Banjo")));
        merge(&mut merged, &diff(&song, &first));
        song = first;
        for level in 1..50 {
            let next = edited(&song, |s| {
                s.parts[6].level_centi_db = level;
                s.parts[0].level_centi_db = -level;
                s.header.tempo_milli_bpm += 1;
            });
            merge(&mut merged, &diff(&song, &next));
            song = next;
        }
        assert_eq!(merged.len(), 3);
        let mut replayed = start.clone();
        apply(&mut replayed, &merged).expect("apply");
        assert_eq!(replayed, song);
        apply(&mut replayed, &inverted(&merged)).expect("invert");
        assert_eq!(replayed, start);
    }
}
