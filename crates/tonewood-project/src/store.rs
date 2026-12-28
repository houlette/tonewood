//! The bundle on disk: `project.json`, the edit journal, the saved history,
//! and recovery.
//!
//! An edit is durable once its journal record is synced. A checkpoint writes
//! the history, then `project.json` (which names the last record it includes),
//! then starts an empty journal; a crash between any two leaves records that
//! replay recognises as already applied.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::disk::{is_dir, is_file, sync_dir, Disk, Step};
use crate::error::{Context, ProjectError};
use crate::history::History;
use crate::model::{Document, Id, Song, FORMAT_VERSION};
use crate::patch::{self, Change};
use crate::validate::{max_id, validate};

pub(crate) const PROJECT_FILE: &str = "project.json";
pub(crate) const AUDIO_DIR: &str = "Audio";
pub(crate) const JOURNAL_DIR: &str = "journal";
const JOURNAL_FILE: &str = "edits.log";
const HISTORY_FILE: &str = "history.json";
const JOURNAL_MAGIC: &str = "tonewood-journal";
/// Version of the journal and history files.
const LOG_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Edit,
    /// An edit that belongs to the undo step before it (a drag).
    Merge,
    Undo,
    Redo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub seq: u64,
    pub kind: Kind,
    pub label: String,
    pub next_id: Id,
    pub changes: Vec<Change>,
}

#[derive(Serialize, Deserialize)]
struct HistoryFile {
    version: u32,
    seq: u64,
    digest: u64,
    #[serde(flatten)]
    history: History,
}

/// What opening a song found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenReport {
    /// Edits taken from the journal that `project.json` did not have yet.
    pub recovered_edits: u64,
    /// Damage and anything that could not be restored, in plain words.
    pub problems: Vec<String>,
    /// Takes whose file is absent, unreadable or shorter than listed.
    pub missing_audio: Vec<String>,
    /// Files in `Audio/` that no take lists, such as a take that was finished
    /// just before a crash.
    pub unreferenced_audio: Vec<String>,
}

pub(crate) struct Loaded {
    pub doc: Document,
    pub history: History,
    pub report: OpenReport,
    /// Files that must be preserved before anything is written.
    pub set_aside: Vec<PathBuf>,
    /// The files on disk need rewriting.
    pub stale: bool,
}

pub(crate) fn journal_path(root: &Path) -> PathBuf {
    root.join(JOURNAL_DIR).join(JOURNAL_FILE)
}

fn history_path(root: &Path) -> PathBuf {
    root.join(JOURNAL_DIR).join(HISTORY_FILE)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// CRC-32 (IEEE), catching any torn or altered record.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0_u32, |crc, &b| {
        (0..8).fold(crc ^ u32::from(b), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & 0_u32.wrapping_sub(c & 1))
        })
    })
}

fn to_json(value: &impl Serialize) -> io::Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(io::Error::from)
}

fn digest(song: &Song) -> io::Result<u64> {
    Ok(fnv1a(&to_json(song)?))
}

pub(crate) fn encode_record(record: &Record) -> io::Result<Vec<u8>> {
    let json = to_json(record)?;
    let mut line = format!("{:08x} ", crc32(&json)).into_bytes();
    line.extend_from_slice(&json);
    line.push(b'\n');
    Ok(line)
}

fn decode_record(line: &[u8]) -> Option<Record> {
    let (crc, json) = (line.get(..8)?, line.get(9..)?);
    let crc = u32::from_str_radix(std::str::from_utf8(crc).ok()?, 16).ok()?;
    (line[8] == b' ' && crc == crc32(json))
        .then(|| serde_json::from_slice(json).ok())
        .flatten()
}

pub(crate) fn encode_project(doc: &Document) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(doc)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Writes everything and returns the new, empty journal.
pub(crate) fn checkpoint(
    disk: &Disk,
    root: &Path,
    doc: &Document,
    history: &History,
) -> io::Result<File> {
    let journal_dir = root.join(JOURNAL_DIR);
    if !is_dir(&journal_dir).map_err(io::Error::other)? {
        fs::create_dir(&journal_dir)?;
    }
    let digest = digest(&doc.song)?;
    let history = to_json(&HistoryFile {
        version: LOG_VERSION,
        seq: doc.journal_seq,
        digest,
        history: history.clone(),
    })?;
    let header = format!(
        "{JOURNAL_MAGIC} {LOG_VERSION} {} {digest:016x}\n",
        doc.journal_seq
    );
    // Every new file is written before any old one is replaced, so running
    // out of space changes nothing.
    let history = disk.stage(&history_path(root), &history, Step::HistoryWrite)?;
    let project = disk.stage(
        &root.join(PROJECT_FILE),
        &encode_project(doc)?,
        Step::ProjectWrite,
    )?;
    let journal = disk.stage(
        &journal_path(root),
        header.as_bytes(),
        Step::JournalWriteNew,
    )?;
    disk.commit(history, Step::HistoryRename)?;
    disk.commit(project, Step::ProjectRename)?;
    disk.step(Step::BundleSync)?;
    sync_dir(root)?;
    let journal = disk.commit(journal, Step::JournalRename)?;
    sync_dir(&journal_dir)?;
    Ok(journal)
}

/// Reads `project.json`, refusing newer formats before looking further.
pub(crate) fn read_project(root: &Path) -> Result<Document, ProjectError> {
    #[derive(Deserialize)]
    struct Version {
        format_version: u32,
    }
    if !is_dir(
        &root
            .canonicalize()
            .context(|| format!("open {}", root.display()))?,
    )? {
        return Err(ProjectError::NotABundle(format!(
            "{} is not a folder",
            root.display()
        )));
    }
    let path = root.join(PROJECT_FILE);
    if !is_file(&path)? {
        return Err(ProjectError::NotABundle(format!(
            "{} has no {PROJECT_FILE}",
            root.display()
        )));
    }
    let bytes = fs::read(&path).context(|| format!("read {}", path.display()))?;
    let corrupt = |e: serde_json::Error| ProjectError::Corrupt(e.to_string());
    let version = serde_json::from_slice::<Version>(&bytes)
        .map_err(corrupt)?
        .format_version;
    if version > FORMAT_VERSION {
        return Err(ProjectError::NewerFormat(version));
    }
    if version != FORMAT_VERSION {
        return Err(ProjectError::Corrupt(format!("unknown format {version}")));
    }
    let mut doc: Document = serde_json::from_slice(&bytes).map_err(corrupt)?;
    validate(&doc.song).map_err(ProjectError::Corrupt)?;
    doc.next_id = doc.next_id.max(max_id(&doc.song).saturating_add(1));
    Ok(doc)
}

/// The history on disk while it has yet to be matched against the song.
struct Saved {
    seq: u64,
    digest: u64,
}

/// Reads the whole bundle and replays the journal, without writing.
pub(crate) fn load(root: &Path, history_limit: usize) -> Result<Loaded, ProjectError> {
    let mut doc = read_project(root)?;
    is_dir(&root.join(AUDIO_DIR))?;
    let mut report = OpenReport::default();
    let mut set_aside = Vec::new();
    let mut history = History::default();
    let mut saved = None;
    let has_journal_dir = is_dir(&root.join(JOURNAL_DIR))?;

    let history_file = history_path(root);
    if has_journal_dir && is_file(&history_file)? {
        let bytes = fs::read(&history_file).context(|| "read the undo history".to_string())?;
        // The version first: a newer file need not parse as this one.
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }
        match serde_json::from_slice::<Version>(&bytes) {
            Ok(v) if v.version > LOG_VERSION => return Err(ProjectError::NewerFormat(v.version)),
            _ => {}
        }
        match serde_json::from_slice::<HistoryFile>(&bytes) {
            Ok(f) if f.version == LOG_VERSION && f.seq >= doc.journal_seq => {
                history = f.history;
                saved = Some(Saved {
                    seq: f.seq,
                    digest: f.digest,
                });
            }
            _ => {
                report
                    .problems
                    .push("the undo history does not belong to this song or is damaged".into());
                set_aside.push(history_file.clone());
            }
        }
    }
    let mut discarded = false;

    // Compares the saved history with the song at the record it was written
    // for.
    macro_rules! match_history {
        () => {
            if saved.as_ref().is_some_and(|s| s.seq == doc.journal_seq) {
                let expected = saved.take().map(|s| s.digest);
                if digest(&doc.song).ok() != expected {
                    history = History::default();
                    discarded = true;
                }
            }
        };
    }
    match_history!();

    let journal_file = journal_path(root);
    let mut journal = Vec::new();
    if has_journal_dir && is_file(&journal_file)? {
        journal = fs::read(&journal_file).context(|| "read the edit journal".to_string())?;
    }
    let mut lines = journal.split_inclusive(|&b| b == b'\n');
    let mut damage = None;
    // Whether the journal is exactly an empty one for this `project.json`.
    let mut clean = false;
    if let Some(header) = lines.next() {
        let text = std::str::from_utf8(header)
            .ok()
            .and_then(|h| h.strip_suffix('\n'));
        let mut words = text.unwrap_or_default().split(' ');
        let magic = words.next() == Some(JOURNAL_MAGIC);
        let version: Option<u32> = words.next().and_then(|v| v.parse().ok());
        let base: Option<u64> = words.next().and_then(|v| v.parse().ok());
        let base_digest = words.next().and_then(|v| u64::from_str_radix(v, 16).ok());
        if magic && version.is_some_and(|v| v > LOG_VERSION) {
            return Err(ProjectError::NewerFormat(version.unwrap_or_default()));
        }
        match (magic, version, base, base_digest) {
            (true, Some(LOG_VERSION), Some(base), Some(base_digest)) => {
                let foreign = base > doc.journal_seq
                    || (base == doc.journal_seq && digest(&doc.song).ok() != Some(base_digest));
                if foreign {
                    damage = Some("does not belong to this project.json".to_string());
                } else {
                    let folded = doc.journal_seq;
                    let mut seq = base;
                    let mut records = 0_u64;
                    for line in lines {
                        let Some(line) = line.strip_suffix(b"\n") else {
                            report.problems.push(
                                "an unfinished last record was dropped; that edit was never \
                                 reported saved"
                                    .into(),
                            );
                            break;
                        };
                        records += 1;
                        let Some(record) = decode_record(line).filter(|r| r.seq == seq + 1) else {
                            damage = Some(format!("is damaged at record {records}"));
                            break;
                        };
                        seq = record.seq;
                        if seq <= folded {
                            continue;
                        }
                        let mut song = doc.song.clone();
                        let applied = patch::apply(&mut song, &record.changes)
                            .map_err(str::to_string)
                            .and_then(|()| validate(&song));
                        if let Err(why) = applied {
                            damage = Some(format!("is damaged at record {records}: {why}"));
                            break;
                        }
                        doc.song = song;
                        doc.journal_seq = seq;
                        doc.next_id = doc.next_id.max(record.next_id);
                        report.recovered_edits += 1;
                        // Records the saved history already covers.
                        if saved.as_ref().map_or(true, |s| s.seq < seq)
                            && !history.replay(
                                seq,
                                record.kind,
                                &record.label,
                                &record.changes,
                                history_limit,
                            )
                        {
                            discarded = true;
                        }
                        match_history!();
                    }
                    clean = records == 0 && base == doc.journal_seq && damage.is_none();
                }
            }
            _ => damage = Some("has an unreadable header".to_string()),
        }
    }
    if let Some(why) = damage {
        report.problems.push(format!(
            "the edit journal {why}; edits before that point were kept and the journal preserved"
        ));
        set_aside.push(journal_file);
    }
    // A history the journal never reached belongs to some other song state.
    if saved.is_some() {
        history = History::default();
        discarded = true;
    }
    if discarded {
        report
            .problems
            .push("the undo history does not match the song, so it starts afresh".into());
        // Keep what was there, unless there is nothing or it is kept already.
        if has_journal_dir && is_file(&history_file)? && !set_aside.contains(&history_file) {
            set_aside.push(history_file);
        }
    }
    let stale = !clean || !set_aside.is_empty();
    Ok(Loaded {
        doc,
        history,
        report,
        set_aside,
        stale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_reference_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn a_record_rejects_any_single_altered_or_missing_byte() {
        let record = Record {
            seq: 7,
            kind: Kind::Edit,
            label: "Tempo changed".into(),
            next_id: 9,
            changes: Vec::new(),
        };
        let line = encode_record(&record).expect("encode");
        let body = &line[..line.len() - 1];
        assert_eq!(decode_record(body), Some(record));
        for i in 0..body.len() {
            let mut bad = body.to_vec();
            bad[i] ^= 1;
            // The one harmless change: the case of a checksum digit.
            let same_crc = i < 8 && body[i].eq_ignore_ascii_case(&bad[i]);
            assert_eq!(decode_record(&bad).is_none(), !same_crc, "byte {i}");
            assert_eq!(decode_record(&body[..i]), None, "cut at {i}");
        }
    }
}
