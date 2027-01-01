//! The `.songproj` bundle (Spec Sections 1.1, 8 and 8.1): the song model, the
//! single edit API, crash-proof saving and undo that survives restarts. Never
//! used on the audio thread; [`Timeline`] builds what the audio thread reads. The format is described in
//! `docs/SONGPROJ_FORMAT.md`.
//!
//! ```no_run
//! use std::time::Duration;
//! use tonewood_project::{Op, Project};
//!
//! let mut song = Project::create("Name.songproj", "Name")?;
//! let edit = song.apply("Tempo changed", &[Op::SetTempo { milli_bpm: 92_000 }])?;
//! song.wait_saved(edit.seq, Duration::from_secs(5))?;
//! song.undo()?;
//! # Ok::<(), tonewood_project::ProjectError>(())
//! ```

mod arrange;
mod audio;
mod comp;
mod cursor;
mod disk;
pub mod effects;
mod error;
mod history;
pub mod instruments;
mod keys;
mod lock;
pub mod model;
mod ops;
mod patch;
mod project;
mod saver;
mod settings;
mod store;
pub mod timeline;
mod validate;
pub mod voices;
pub mod words;

pub use comp::{homes_of, without, Stretch};
pub use cursor::Shape;
pub use disk::{Hook, Step};
pub use effects::EffectKind;
pub use error::ProjectError;
pub use history::DEFAULT_HISTORY_LIMIT;
pub use instruments::InstrumentKind;
pub use keys::{without_notes, PlayedControl, PlayedKey, PlayedKeys};
pub use model::{Document, Id, Position, Song, Target, FORMAT_VERSION, PPQ};
pub use ops::Op;
pub use project::{inspect, Applied, Heard, Inspection, Options, Project};
pub use saver::SaveStatus;
pub use store::OpenReport;
pub use timeline::Timeline;
pub use voices::Voice;
