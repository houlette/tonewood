//! The disk thread. It alone writes the journal and checkpoints, so editing
//! never waits for the disk and records queued during a slow sync share the
//! next one.

use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::disk::{Disk, Step};
use crate::error::ProjectError;
use crate::history::History;
use crate::model::Document;
use crate::store;

/// Whether the song on screen is the song on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveStatus {
    Saved,
    /// Edits still on their way to disk.
    Saving {
        pending: u64,
    },
    /// Writing failed. `unsaved` edits are in memory only and no more are
    /// accepted until a retry succeeds.
    Failed {
        reason: String,
        unsaved: u64,
    },
}

pub(crate) enum Message {
    Record { seq: u64, line: Vec<u8> },
    Checkpoint(Box<(Document, History)>),
}

#[derive(Default)]
struct State {
    saved_seq: u64,
    failed: Option<String>,
    /// Checkpoints attempted so far.
    checkpoints: u64,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct Saver {
    shared: Arc<Shared>,
    queue: Option<Sender<Message>>,
    worker: Option<JoinHandle<()>>,
    checkpoints_sent: u64,
}

struct Worker {
    root: PathBuf,
    disk: Disk,
    journal: Option<File>,
    shared: Arc<Shared>,
}

impl Worker {
    fn run(mut self, queue: &Receiver<Message>) {
        let mut next = None;
        loop {
            let Some(message) = next.take().or_else(|| queue.recv().ok()) else {
                return;
            };
            match message {
                Message::Record { mut seq, mut line } => {
                    // Gather what queued up behind it into one sync.
                    while let Ok(more) = queue.try_recv() {
                        match more {
                            Message::Record { seq: s, line: l } => {
                                seq = s;
                                line.extend_from_slice(&l);
                            }
                            checkpoint @ Message::Checkpoint(_) => {
                                next = Some(checkpoint);
                                break;
                            }
                        }
                    }
                    self.append(seq, &line);
                }
                Message::Checkpoint(snapshot) => self.checkpoint(&snapshot),
            }
        }
    }

    fn append(&mut self, seq: u64, lines: &[u8]) {
        // After a failure the journal's tail is unknown; only a checkpoint,
        // which starts a new one, may follow.
        if self.shared.lock().failed.is_some() {
            return;
        }
        let disk = &self.disk;
        let written = match &mut self.journal {
            Some(journal) => (|| {
                disk.step(Step::JournalWrite)?;
                journal.write_all(lines)?;
                disk.step(Step::JournalSync)?;
                journal.sync_data()
            })(),
            None => Err(io::Error::other("no edit journal is open")),
        };
        let mut state = self.shared.lock();
        match written {
            Ok(()) => state.saved_seq = state.saved_seq.max(seq),
            Err(e) => state.failed = Some(format!("cannot write the edit journal: {e}")),
        }
        self.shared.changed.notify_all();
    }

    fn checkpoint(&mut self, snapshot: &(Document, History)) {
        let (doc, history) = snapshot;
        let written = store::checkpoint(&self.disk, &self.root, doc, history);
        let mut state = self.shared.lock();
        match written {
            Ok(journal) => {
                self.journal = Some(journal);
                state.saved_seq = state.saved_seq.max(doc.journal_seq);
                state.failed = None;
            }
            Err(e) => {
                // The old handle may name a replaced file.
                self.journal = None;
                state.failed = Some(format!("cannot save the song: {e}"));
            }
        }
        state.checkpoints += 1;
        self.shared.changed.notify_all();
    }
}

impl Saver {
    /// `journal` is the open journal, if the files on disk need no rewriting.
    pub fn start(
        root: PathBuf,
        disk: Disk,
        journal: Option<File>,
        saved_seq: u64,
    ) -> Result<Self, ProjectError> {
        let shared = Arc::new(Shared::default());
        shared.lock().saved_seq = saved_seq;
        let (queue, receiver) = channel();
        let worker = Worker {
            root,
            disk,
            journal,
            shared: Arc::clone(&shared),
        };
        let worker = thread::Builder::new()
            .name("songproj-saver".into())
            .spawn(move || worker.run(&receiver))
            .map_err(|e| ProjectError::Io("start the saving thread".into(), e))?;
        Ok(Self {
            shared,
            queue: Some(queue),
            worker: Some(worker),
            checkpoints_sent: 0,
        })
    }

    pub fn send(&mut self, message: Message) {
        if matches!(message, Message::Checkpoint(_)) {
            self.checkpoints_sent += 1;
        }
        if let Some(queue) = &self.queue {
            if queue.send(message).is_err() {
                self.shared.lock().failed = Some("the saving thread stopped".into());
            }
        }
    }

    pub fn failure(&self) -> Option<String> {
        self.shared.lock().failed.clone()
    }

    pub fn status(&self, seq: u64) -> SaveStatus {
        let state = self.shared.lock();
        let pending = seq.saturating_sub(state.saved_seq);
        match &state.failed {
            Some(reason) => SaveStatus::Failed {
                reason: reason.clone(),
                unsaved: pending,
            },
            None if pending > 0 => SaveStatus::Saving { pending },
            None => SaveStatus::Saved,
        }
    }

    fn wait(
        &self,
        timeout: Duration,
        done: impl Fn(&State) -> Option<Result<(), ProjectError>>,
    ) -> Result<(), ProjectError> {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.lock();
        loop {
            if let Some(result) = done(&state) {
                return result;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || self.worker.as_ref().map_or(true, JoinHandle::is_finished) {
                return Err(ProjectError::Timeout);
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Waits until the record `seq` is durable.
    pub fn wait_saved(&self, seq: u64, timeout: Duration) -> Result<(), ProjectError> {
        self.wait(timeout, |s| {
            if s.saved_seq >= seq {
                Some(Ok(()))
            } else {
                s.failed.clone().map(|r| Err(ProjectError::SaveFailed(r)))
            }
        })
    }

    /// Waits for every checkpoint sent so far.
    pub fn wait_checkpoints(&self, timeout: Duration) -> Result<(), ProjectError> {
        let sent = self.checkpoints_sent;
        self.wait(timeout, |s| {
            (s.checkpoints >= sent).then(|| match &s.failed {
                Some(r) => Err(ProjectError::SaveFailed(r.clone())),
                None => Ok(()),
            })
        })
    }
}

impl Drop for Saver {
    /// Finishes what is queued before the bundle is unlocked.
    fn drop(&mut self) {
        self.queue = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
