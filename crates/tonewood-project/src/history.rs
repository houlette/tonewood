//! Undo and redo stacks.

use serde::{Deserialize, Serialize};

use crate::patch::{self, Change};
use crate::store::Kind;

/// Undo steps kept by default.
pub const DEFAULT_HISTORY_LIMIT: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Step {
    /// Plain-language name, such as "Bass level changed".
    pub label: String,
    /// The journal record that last added to this step. A drag update belongs
    /// to it only if it is the very next record.
    #[serde(default)]
    pub seq: u64,
    pub changes: Vec<Change>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct History {
    /// Oldest first.
    pub undo: Vec<Step>,
    /// Last undone at the end.
    pub redo: Vec<Step>,
}

impl History {
    /// Records edit number `seq`, or with `merge` folds it into the latest
    /// step.
    pub(crate) fn edit(
        &mut self,
        seq: u64,
        label: &str,
        changes: &[Change],
        merge: bool,
        limit: usize,
    ) {
        self.redo.clear();
        match self.undo.last_mut() {
            Some(step) if merge => {
                patch::merge(&mut step.changes, changes);
                step.seq = seq;
            }
            _ => self.undo.push(Step {
                label: label.to_string(),
                seq,
                changes: changes.to_vec(),
            }),
        }
        let excess = self.undo.len().saturating_sub(limit);
        self.undo.drain(..excess);
    }

    /// Brings the history up to date with a journal record being replayed.
    /// Returns false if the record does not follow from this history, which
    /// then starts afresh: an earlier part of it is missing.
    pub(crate) fn replay(
        &mut self,
        seq: u64,
        kind: Kind,
        label: &str,
        changes: &[Change],
        limit: usize,
    ) -> bool {
        let follows = match kind {
            Kind::Edit => true,
            // With no steps at all, the rest of a drag simply starts one.
            Kind::Merge => {
                self.redo.is_empty() && self.undo.last().map_or(true, |s| s.seq + 1 == seq)
            }
            Kind::Undo => self
                .undo
                .last()
                .is_some_and(|s| patch::inverted(&s.changes) == changes),
            Kind::Redo => self.redo.last().is_some_and(|s| s.changes == changes),
        };
        if !follows {
            *self = Self::default();
        }
        match kind {
            Kind::Edit | Kind::Merge => {
                self.edit(seq, label, changes, kind == Kind::Merge, limit);
            }
            Kind::Undo => self.undone(),
            Kind::Redo => self.redone(),
        }
        follows
    }

    pub(crate) fn undone(&mut self) {
        if let Some(step) = self.undo.pop() {
            self.redo.push(step);
        }
    }

    pub(crate) fn redone(&mut self) {
        if let Some(step) = self.redo.pop() {
            self.undo.push(step);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_steps_fall_off_and_a_new_edit_drops_redo() {
        let mut h = History::default();
        for (seq, label) in (1..).zip(["a", "b", "c", "d"]) {
            h.edit(seq, label, &[], false, 3);
        }
        assert_eq!(h.undo.len(), 3);
        assert_eq!(h.undo[0].label, "b");
        h.undone();
        h.edit(5, "e", &[], false, 3);
        assert!(h.redo.is_empty());
    }
}
