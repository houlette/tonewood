//! Undo and redo stacks.

use serde::{Deserialize, Serialize};

use crate::patch::{self, Change};

/// Undo steps kept by default.
pub const DEFAULT_HISTORY_LIMIT: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Step {
    /// Plain-language name, such as "Bass level changed".
    pub label: String,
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
    /// Records a new edit, or with `merge` folds it into the latest one.
    pub(crate) fn edit(&mut self, label: &str, changes: &[Change], merge: bool, limit: usize) {
        self.redo.clear();
        match self.undo.last_mut() {
            Some(step) if merge => patch::merge(&mut step.changes, changes),
            _ => self.undo.push(Step {
                label: label.to_string(),
                changes: changes.to_vec(),
            }),
        }
        let excess = self.undo.len().saturating_sub(limit);
        self.undo.drain(..excess);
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
        for label in ["a", "b", "c", "d"] {
            h.edit(label, &[], false, 3);
        }
        assert_eq!(h.undo.len(), 3);
        assert_eq!(h.undo[0].label, "b");
        h.undone();
        h.edit("e", &[], false, 3);
        assert!(h.redo.is_empty());
    }
}
