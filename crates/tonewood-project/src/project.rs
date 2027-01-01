//! An open song: the one place edits are made.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tonewood_dsp::{SampleRate, WavLayout};

use crate::arrange;
use crate::audio;
use crate::comp::{self, Stretch};
use crate::cursor::{self, Shape};
use crate::disk::{is_dir, sync_dir, Disk, Hook, Step};
use crate::error::{Context, ProjectError};
use crate::history::{History, DEFAULT_HISTORY_LIMIT};
use crate::keys::{self, PlayedKeys};
use crate::lock::Lock;
use crate::model::{Document, Extra, Home, Id, Song};
use crate::ops::{self, Op};
use crate::patch::{self, Change};
use crate::saver::{Message, SaveStatus, Saver};
use crate::store::{self, Kind, OpenReport, Record};
use crate::timeline::Timeline;
use crate::validate::validate;
use crate::words;

/// Settings for an open song.
#[derive(Clone)]
pub struct Options {
    /// Undo steps kept.
    pub history_limit: usize,
    /// Journal records between automatic checkpoints.
    pub checkpoint_records: u64,
    /// Test hook run before each filesystem step.
    pub hook: Option<Hook>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            history_limit: DEFAULT_HISTORY_LIMIT,
            checkpoint_records: 1000,
            hook: None,
        }
    }
}

/// Journal bytes that also trigger a checkpoint.
const CHECKPOINT_BYTES: usize = 4 << 20;

/// An edit that was accepted. It is saved once
/// [`Project::wait_saved`] succeeds for `seq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub seq: u64,
    /// Ids of the objects the operations created, in order.
    pub created: Vec<Id>,
}

/// An open `.songproj`, holding its write lock.
pub struct Project {
    root: PathBuf,
    doc: Document,
    history: History,
    report: OpenReport,
    options: Options,
    disk: Disk,
    /// Key of the drag whose undo step is still open.
    gesture: Option<String>,
    records: u64,
    bytes: usize,
    // Declared before the lock, so writing stops before the bundle unlocks.
    saver: Saver,
    _lock: Lock,
}

/// A song read without opening it for writing.
#[derive(Debug, Clone)]
pub struct Inspection {
    pub document: Document,
    pub report: OpenReport,
    pub undo_steps: usize,
    pub redo_steps: usize,
    /// Another process is writing, so this may be mid-save.
    pub in_use: bool,
}

/// Reads and checks a song without changing anything on disk.
pub fn inspect(path: impl AsRef<Path>) -> Result<Inspection, ProjectError> {
    let root = path.as_ref();
    let in_use = Lock::held(root);
    let mut loaded = store::load(root, DEFAULT_HISTORY_LIMIT)?;
    (
        loaded.report.missing_audio,
        loaded.report.unreferenced_audio,
    ) = audio::survey(root, &loaded.doc.song);
    Ok(Inspection {
        document: loaded.doc,
        report: loaded.report,
        undo_steps: loaded.history.undo.len(),
        redo_steps: loaded.history.redo.len(),
        in_use,
    })
}

impl Project {
    /// Creates a new song at `path`, which must not exist, and opens it.
    pub fn create(path: impl AsRef<Path>, title: &str) -> Result<Self, ProjectError> {
        Self::create_with(path, title, Options::default())
    }

    pub fn create_with(
        path: impl AsRef<Path>,
        title: &str,
        options: Options,
    ) -> Result<Self, ProjectError> {
        let root = path.as_ref();
        let file_name = root.file_name().and_then(|n| n.to_str());
        let Some(file_name) = file_name.filter(|n| n.ends_with(".songproj")) else {
            return Err(ProjectError::Invalid(
                "a song's name ends in .songproj".into(),
            ));
        };
        if fs::symlink_metadata(root).is_ok() {
            return Err(ProjectError::Invalid(format!(
                "{} already exists",
                root.display()
            )));
        }
        let doc = Document::new(title);
        validate(&doc.song).map_err(ProjectError::Invalid)?;
        let parent = match root.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        // Built beside its final name, so a crash leaves no half a song.
        let staging = parent.join(format!(".{file_name}.{}.new", std::process::id()));
        let disk = Disk {
            hook: options.hook.clone(),
        };
        let built = (|| {
            fs::create_dir(&staging)?;
            fs::create_dir(staging.join(store::AUDIO_DIR))?;
            store::checkpoint(&disk, &staging, &doc, &History::default())?;
            fs::rename(&staging, root)?;
            sync_dir(parent)
        })();
        if built.is_err() {
            let _ = fs::remove_dir_all(&staging);
        }
        built.context(|| format!("create {}", root.display()))?;
        Self::open_with(root, options)
    }

    /// Opens a song for writing, recovering anything a crash left in the
    /// journal. See [`Self::report`] for what was found.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, ProjectError> {
        Self::open_with(path, Options::default())
    }

    pub fn open_with(path: impl AsRef<Path>, options: Options) -> Result<Self, ProjectError> {
        let root = path.as_ref().to_path_buf();
        // A newer song is refused before anything, even the lock file, is
        // written into it.
        store::read_project(&root)?;
        let lock = Lock::acquire(&root)?;
        let mut loaded = store::load(&root, options.history_limit)?;
        let disk = Disk {
            hook: options.hook.clone(),
        };
        for path in &loaded.set_aside {
            let kept = crate::disk::set_aside(path)
                .context(|| format!("preserve {} before repairing it", path.display()))?;
            loaded
                .report
                .problems
                .push(format!("kept a copy as {}", kept.display()));
        }
        let audio = root.join(store::AUDIO_DIR);
        if !is_dir(&audio)? {
            fs::create_dir(&audio).context(|| "create Audio/".to_string())?;
        }
        (
            loaded.report.missing_audio,
            loaded.report.unreferenced_audio,
        ) = audio::survey(&root, &loaded.doc.song);

        // A clean journal can be appended to; anything else is rewritten.
        let journal = if loaded.stale {
            None
        } else {
            let path = store::journal_path(&root);
            let file = OpenOptions::new()
                .append(true)
                .open(&path)
                .context(|| format!("write to {}", path.display()))?;
            Some(file)
        };
        // Everything loaded came from disk.
        let saved = loaded.doc.journal_seq;
        let saver = Saver::start(root.clone(), disk.clone(), journal, saved)?;
        let mut project = Self {
            root,
            doc: loaded.doc,
            history: loaded.history,
            report: loaded.report,
            options,
            disk,
            gesture: None,
            records: 0,
            bytes: 0,
            saver,
            _lock: lock,
        };
        if loaded.stale {
            project.send_checkpoint();
            // A failure leaves the song readable with a Failed status.
            let _ = project.saver.wait_checkpoints(Duration::from_secs(60));
        }
        Ok(project)
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    pub fn song(&self) -> &Song {
        &self.doc.song
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn report(&self) -> &OpenReport {
        &self.report
    }

    pub fn status(&self) -> SaveStatus {
        self.saver.status(self.doc.journal_seq)
    }

    /// Waits until the edit numbered `seq` is on disk.
    pub fn wait_saved(&self, seq: u64, timeout: Duration) -> Result<(), ProjectError> {
        self.saver.wait_saved(seq, timeout)
    }

    /// Waits until every accepted edit is on disk and the saving thread has
    /// nothing left to write.
    pub fn flush(&self, timeout: Duration) -> Result<(), ProjectError> {
        self.saver.wait_saved(self.doc.journal_seq, timeout)?;
        // An automatic checkpoint may still be renaming files.
        self.saver.wait_checkpoints(timeout)
    }

    fn send_checkpoint(&mut self) {
        self.records = 0;
        self.bytes = 0;
        let snapshot = Box::new((self.doc.clone(), self.history.clone()));
        self.saver.send(Message::Checkpoint(snapshot));
    }

    /// Rewrites `project.json` and empties the journal.
    pub fn checkpoint(&mut self, timeout: Duration) -> Result<(), ProjectError> {
        self.send_checkpoint();
        self.saver.wait_checkpoints(timeout)
    }

    /// After a failed save: writes the whole song as it now is.
    pub fn retry(&mut self, timeout: Duration) -> Result<(), ProjectError> {
        self.checkpoint(timeout)
    }

    /// Checkpoints and closes. On error the journal still holds every edit
    /// that was reported saved.
    pub fn close(mut self, timeout: Duration) -> Result<(), ProjectError> {
        self.checkpoint(timeout)
    }

    fn writable(&self) -> Result<(), ProjectError> {
        match self.saver.failure() {
            Some(reason) => Err(ProjectError::SaveFailed(reason)),
            None => Ok(()),
        }
    }

    /// Queues the record of a change already made to `self.doc`.
    fn record(
        &mut self,
        kind: Kind,
        label: &str,
        changes: Vec<Change>,
    ) -> Result<u64, ProjectError> {
        self.doc.journal_seq += 1;
        let record = Record {
            seq: self.doc.journal_seq,
            kind,
            label: label.to_string(),
            next_id: self.doc.next_id,
            changes,
        };
        let line = store::encode_record(&record).context(|| "encode an edit".to_string())?;
        self.records += 1;
        self.bytes += line.len();
        self.saver.send(Message::Record {
            seq: record.seq,
            line,
        });
        if self.records >= self.options.checkpoint_records || self.bytes >= CHECKPOINT_BYTES {
            self.send_checkpoint();
        }
        Ok(self.doc.journal_seq)
    }

    fn edit(
        &mut self,
        label: &str,
        operations: &[Op],
        gesture: Option<&str>,
    ) -> Result<Applied, ProjectError> {
        self.writable()?;
        let mut song = self.doc.song.clone();
        let mut next_id = self.doc.next_id;
        let mut created = Vec::new();
        for op in operations {
            ops::perform(&mut song, op, &mut next_id, &mut created)
                .and_then(|()| validate(&song))
                .map_err(ProjectError::Invalid)?;
        }
        let changes = patch::diff(&self.doc.song, &song);
        if changes.is_empty() {
            return Ok(Applied {
                seq: self.doc.journal_seq,
                created,
            });
        }
        let merge = gesture.is_some()
            && self.gesture.as_deref() == gesture
            && self.history.redo.is_empty()
            && !self.history.undo.is_empty();
        self.gesture = gesture.map(str::to_string);
        self.history.edit(
            self.doc.journal_seq + 1,
            label,
            &changes,
            merge,
            self.options.history_limit,
        );
        self.doc.song = song;
        self.doc.next_id = next_id;
        let kind = if merge { Kind::Merge } else { Kind::Edit };
        let seq = self.record(kind, label, changes)?;
        Ok(Applied { seq, created })
    }

    /// Applies the operations, all or none, as one undo step named `label`.
    pub fn apply(&mut self, label: &str, operations: &[Op]) -> Result<Applied, ProjectError> {
        self.edit(label, operations, None)
    }

    /// As [`Self::apply`] for operations that change the order or the lengths
    /// of the active arrangement's sections: recordings that cross from one
    /// into another are cut there, so that each section keeps its own bars.
    pub fn arrange(&mut self, label: &str, operations: &[Op]) -> Result<Applied, ProjectError> {
        self.writable()?;
        let edits = arrange::arrange(&self.doc.song, operations, self.doc.next_id)
            .map_err(ProjectError::Invalid)?;
        self.apply(label, &edits)
    }

    /// Replaces the words and chords of a section by `text`; see [`words`].
    pub fn set_words(
        &mut self,
        label: &str,
        section: Id,
        text: &str,
    ) -> Result<Applied, ProjectError> {
        self.writable()?;
        let edits = words::set(&self.doc.song, section, text).map_err(ProjectError::Invalid)?;
        self.apply(label, &edits)
    }

    /// Shapes the recordings `clips`, which are one to the eye, such as two
    /// mics; see [`Shape`]. With a `gesture`, as [`Self::drag`].
    pub fn shape(
        &mut self,
        gesture: Option<&str>,
        label: &str,
        clips: &[Id],
        shape: Shape,
        rate: SampleRate,
    ) -> Result<Applied, ProjectError> {
        self.writable()?;
        let edits = cursor::shape(&self.doc.song, clips, shape, rate, self.doc.next_id)
            .map_err(ProjectError::Invalid)?;
        self.edit(label, &edits, gesture)
    }

    /// As [`Self::apply`], for a control being dragged: consecutive calls
    /// with the same `gesture` make one undo step.
    pub fn drag(
        &mut self,
        gesture: &str,
        label: &str,
        operations: &[Op],
    ) -> Result<Applied, ProjectError> {
        self.edit(label, operations, Some(gesture))
    }

    /// The control was released; the next drag is a new undo step.
    pub fn end_drag(&mut self) {
        self.gesture = None;
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo.last().map(|s| s.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.history.redo.last().map(|s| s.label.as_str())
    }

    pub fn undo_steps(&self) -> usize {
        self.history.undo.len()
    }

    pub fn redo_steps(&self) -> usize {
        self.history.redo.len()
    }

    /// Takes back the latest step. `None` if there is nothing to undo.
    pub fn undo(&mut self) -> Result<Option<Applied>, ProjectError> {
        self.step_history(Kind::Undo)
    }

    pub fn redo(&mut self) -> Result<Option<Applied>, ProjectError> {
        self.step_history(Kind::Redo)
    }

    fn step_history(&mut self, kind: Kind) -> Result<Option<Applied>, ProjectError> {
        self.writable()?;
        self.gesture = None;
        let step = match kind {
            Kind::Undo => self.history.undo.last(),
            _ => self.history.redo.last(),
        };
        let Some(step) = step else {
            return Ok(None);
        };
        let changes = if kind == Kind::Undo {
            patch::inverted(&step.changes)
        } else {
            step.changes.clone()
        };
        let label = step.label.clone();
        let mut song = self.doc.song.clone();
        let applied = patch::apply(&mut song, &changes)
            .map_err(str::to_string)
            .and_then(|()| validate(&song));
        if applied.is_err() {
            // Keeping the step would block every step under it for good.
            self.history = History::default();
            self.send_checkpoint();
            return Err(ProjectError::HistoryLost);
        }
        self.doc.song = song;
        if kind == Kind::Undo {
            self.history.undone();
        } else {
            self.history.redone();
        }
        let seq = self.record(kind, &label, changes)?;
        Ok(Some(Applied {
            seq,
            created: Vec::new(),
        }))
    }

    /// A path in `Audio/` that neither a file nor a take uses, for recording
    /// straight into the song: `name` with ".wav", and a number if need be. A
    /// crash then leaves what was recorded where the report lists it.
    pub fn take_path(&self, name: &str) -> Result<PathBuf, ProjectError> {
        // Added first: a dot in a part's name starts no extension.
        let file = audio::free_name(&self.root, &self.doc.song, &format!("{name}.wav"))?;
        Ok(self.root.join(store::AUDIO_DIR).join(file))
    }

    /// Moves a finished take into `Audio/` and lists it, returning its id once
    /// that is saved. A source on another volume is copied and left in place.
    /// A file already in `Audio/`, such as one the report lists as
    /// unreferenced, is just listed.
    pub fn adopt_take(
        &mut self,
        source: impl AsRef<Path>,
        name: &str,
        timeout: Duration,
    ) -> Result<Id, ProjectError> {
        self.writable()?;
        let layout = audio::layout(source.as_ref())?;
        let takes = self.adopt(
            source.as_ref(),
            &layout,
            "Take added",
            &[name.to_string()],
            Vec::new(),
            timeout,
        )?;
        only(&takes)
    }

    /// As [`Self::adopt_take`], and places the take on `part` where it was
    /// played, in the active arrangement, as one undo step named `label`. The
    /// file says at which frame that was; `latency_frames` is how much later
    /// than that its sound comes.
    pub fn place_take(
        &mut self,
        source: impl AsRef<Path>,
        part: Id,
        name: &str,
        label: &str,
        latency_frames: u64,
        timeout: Duration,
    ) -> Result<Id, ProjectError> {
        let layout = audio::layout(source.as_ref())?;
        let heard = Heard {
            at: layout.spec.time_reference,
            offset: latency_frames,
            frames: layout.frames.saturating_sub(latency_frames),
        };
        self.place(
            source.as_ref(),
            &layout,
            part,
            name,
            label,
            heard,
            None,
            Vec::new(),
            timeout,
        )
    }

    /// As [`Self::place_take`] for a take recorded with a run-up to `stretch`
    /// and on past it, or up to a stop. Only what it has in the stretch is
    /// heard, in place of what the part had there; all of it can be chosen
    /// later.
    #[allow(clippy::too_many_arguments)]
    pub fn punch_take(
        &mut self,
        source: impl AsRef<Path>,
        part: Id,
        name: &str,
        label: &str,
        latency_frames: u64,
        stretch: Stretch,
        timeout: Duration,
    ) -> Result<Id, ProjectError> {
        let layout = audio::layout(source.as_ref())?;
        let heard = Heard {
            at: layout.spec.time_reference,
            offset: latency_frames,
            frames: layout.frames.saturating_sub(latency_frames),
        };
        self.place(
            source.as_ref(),
            &layout,
            part,
            name,
            label,
            heard,
            Some(stretch),
            Vec::new(),
            timeout,
        )
    }

    /// As [`Self::punch_take`] for a recording made while `stretch` was
    /// repeated: every pass becomes a take of its own, all in the one file, the
    /// first called `name` and the others after it. The last whole pass is
    /// heard. Returns the takes in the order they were played.
    #[allow(clippy::too_many_arguments)]
    pub fn loop_take(
        &mut self,
        source: impl AsRef<Path>,
        part: Id,
        name: &str,
        label: &str,
        latency_frames: u64,
        stretch: Stretch,
        timeout: Duration,
    ) -> Result<Vec<Id>, ProjectError> {
        self.writable()?;
        let layout = audio::layout(source.as_ref())?;
        let song = &self.doc.song;
        let rate = layout.spec.sample_rate;
        let place = [layout.spec.time_reference, latency_frames, layout.frames];
        let homes =
            comp::passes(song, part, rate, stretch, place).map_err(ProjectError::Invalid)?;
        // The ids that adding the takes and then the clip give out.
        let takes: Vec<Id> = (self.doc.next_id..).take(homes.len()).collect();
        let clip = self.doc.next_id + homes.len() as Id;
        let whole = |home: &&Home| home.length_frames >= stretch.to - stretch.from;
        let heard = homes.iter().rposition(|h| whole(&h)).unwrap_or(0);
        let mut edits: Vec<Op> = takes
            .iter()
            .zip(&homes)
            .map(|(&take, home)| Op::SetTakeHome {
                take,
                part,
                at: home.at.clone(),
                source_offset_frames: home.source_offset_frames,
                length_frames: home.length_frames,
            })
            .collect();
        edits.extend(
            comp::choose(song, takes[heard], &homes[heard], rate, stretch, clip)
                .map_err(ProjectError::Invalid)?,
        );
        let names: Vec<String> = (1..=homes.len())
            .map(|pass| match pass {
                1 => name.to_string(),
                _ => format!("{name}, pass {pass}"),
            })
            .collect();
        self.adopt(source.as_ref(), &layout, label, &names, edits, timeout)
    }

    /// Has `take` heard in `stretch`, counted at the take's own rate, in place
    /// of what its part has there. As far as the take reaches; refused if it
    /// has nothing there.
    pub fn choose_take(
        &mut self,
        label: &str,
        take: Id,
        stretch: Stretch,
    ) -> Result<Applied, ProjectError> {
        self.writable()?;
        let song = &self.doc.song;
        let rate = song.takes.iter().find(|t| t.id == take);
        let edits = SampleRate::try_from_hz(rate.map_or(0, |t| t.sample_rate))
            .map_err(|e| e.to_string())
            .and_then(|rate| comp::choose_all(song, take, rate, stretch, self.doc.next_id))
            .map_err(ProjectError::Invalid)?;
        self.apply(label, &edits)
    }

    /// As [`Self::place_take`] for a file of which only a part is to be heard;
    /// the rest of it stays in the file. What was played on a keyboard at the
    /// same time comes along, in the same undo step.
    #[allow(clippy::too_many_arguments)]
    pub fn place_part(
        &mut self,
        source: impl AsRef<Path>,
        part: Id,
        name: &str,
        label: &str,
        heard: Heard,
        keys: Option<&PlayedKeys>,
        timeout: Duration,
    ) -> Result<Id, ProjectError> {
        let layout = audio::layout(source.as_ref())?;
        let keys = keys.map(|k| keys::add(&self.doc.song, k)).transpose();
        let keys = keys.map_err(ProjectError::Invalid)?.unwrap_or_default();
        self.place(
            source.as_ref(),
            &layout,
            part,
            name,
            label,
            heard,
            None,
            keys,
            timeout,
        )
    }

    /// Adds only what was played on a keyboard.
    pub fn place_keys(
        &mut self,
        label: &str,
        keys: &PlayedKeys,
        timeout: Duration,
    ) -> Result<(), ProjectError> {
        self.writable()?;
        let edits = keys::add(&self.doc.song, keys).map_err(ProjectError::Invalid)?;
        let applied = self.apply(label, &edits)?;
        self.wait_saved(applied.seq, timeout)
    }

    /// Adds what was recorded from a keyboard in `stretch`, in place of the
    /// notes its part has there. `keys` counts from `lead` frames before where
    /// it says. Refused if no key was played there, and then nothing changes.
    pub fn record_keys(
        &mut self,
        label: &str,
        keys: &PlayedKeys,
        lead: u64,
        stretch: Stretch,
        timeout: Duration,
    ) -> Result<(), ProjectError> {
        self.writable()?;
        let edits = keys::replace(&self.doc.song, keys, lead, stretch, self.doc.next_id)
            .map_err(ProjectError::Invalid)?;
        let applied = self.apply(label, &edits)?;
        self.wait_saved(applied.seq, timeout)
    }

    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self,
        source: &Path,
        layout: &WavLayout,
        part: Id,
        name: &str,
        label: &str,
        heard: Heard,
        punched: Option<Stretch>,
        more: Vec<Op>,
        timeout: Duration,
    ) -> Result<Id, ProjectError> {
        self.writable()?;
        let song = &self.doc.song;
        if song.part(part).is_none() {
            return Err(ProjectError::Invalid(format!("no part {part}")));
        }
        let timeline = Timeline::new(
            song,
            song.header.active_arrangement,
            layout.spec.sample_rate,
        )
        .map_err(ProjectError::Invalid)?;
        let start = i64::try_from(heard.at)
            .map_err(|_| ProjectError::Invalid("the take starts too late".into()))?;
        // Ticks and frames do not line up: the clip starts on the first tick
        // that the take covers, and the rest waits before it.
        let map = timeline.map();
        let mut tick = map.tick_at(start);
        if map.sample_of(tick) < start {
            tick += 1;
        }
        let skipped = u64::try_from(map.sample_of(tick) - start).unwrap_or(0);
        let offset = heard.offset.saturating_add(skipped);
        let frames = heard
            .frames
            .saturating_sub(skipped)
            .min(layout.frames.saturating_sub(offset));
        if frames == 0 {
            return Err(ProjectError::Invalid(
                "the take is too short to hear anything of it".into(),
            ));
        }
        let home = Home {
            part,
            at: timeline.position_of(tick),
            source_offset_frames: offset,
            length_frames: frames,
            extra: Extra::new(),
        };
        // The ids that adding the take and then its clip give out.
        let (take, clip) = (self.doc.next_id, self.doc.next_id + 1);
        let mut edits = vec![Op::SetTakeHome {
            take,
            part,
            at: home.at.clone(),
            source_offset_frames: offset,
            length_frames: frames,
        }];
        match punched {
            None => edits.push(Op::AddClip {
                part,
                lane: None,
                take,
                at: home.at,
                source_offset_frames: offset,
                length_frames: frames,
            }),
            Some(stretch) => edits.extend(
                comp::choose(song, take, &home, layout.spec.sample_rate, stretch, clip)
                    .map_err(ProjectError::Invalid)?,
            ),
        }
        edits.extend(more);
        let names = [name.to_string()];
        only(&self.adopt(source, layout, label, &names, edits, timeout)?)
    }

    /// Puts a finished file in the pool and lists it as a take for each of
    /// `names`, then does `placing`.
    fn adopt(
        &mut self,
        source: &Path,
        layout: &WavLayout,
        label: &str,
        names: &[String],
        placing: Vec<Op>,
        timeout: Duration,
    ) -> Result<Vec<Id>, ProjectError> {
        let imported = audio::import(&self.disk, &self.root, &self.doc.song, source)?;
        let ops: Vec<Op> = names
            .iter()
            .map(|name| Op::AddTake {
                file: imported.file.clone(),
                name: name.clone(),
                frames: layout.frames,
                sample_rate: layout.spec.sample_rate.as_hz(),
                channels: layout.spec.channels,
            })
            .chain(placing)
            .collect();
        let applied = self.apply(label, &ops)?;
        self.wait_saved(applied.seq, timeout)?;
        self.report
            .unreferenced_audio
            .retain(|f| *f != imported.file);
        if let Some(source) = imported.source {
            // Only the old name goes; a failure leaves a harmless duplicate.
            let _ = self
                .disk
                .step(Step::SourceRemove)
                .and_then(|()| fs::remove_file(&source));
        }
        Ok(applied.created.into_iter().take(names.len()).collect())
    }
}

fn only(takes: &[Id]) -> Result<Id, ProjectError> {
    let first = takes.first().copied();
    first.ok_or_else(|| ProjectError::Invalid("no take was added".into()))
}

/// The part of a file that is to be heard, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heard {
    /// Transport frame at which it starts.
    pub at: u64,
    /// Frames of the file before it.
    pub offset: u64,
    /// Those the file does not have are left out.
    pub frames: u64,
}

impl Drop for Project {
    /// Leaves `project.json` current. [`Self::close`] reports whether it did.
    fn drop(&mut self) {
        if self.records > 0 && self.saver.failure().is_none() {
            self.send_checkpoint();
        }
    }
}
