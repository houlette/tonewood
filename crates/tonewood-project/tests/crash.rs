//! Crash safety: torn and damaged journals, a stop between any two filesystem
//! steps, failing disks, a killed process and a second writer.

mod common;

use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use common::*;
use tonewood_project::{
    inspect, Hook, Op, Options, Position, Project, ProjectError, SaveStatus, Song, Step,
};

const ENOSPC: i32 = 28;
const EROFS: i32 = 30;

fn line(text: impl Into<String>) -> Op {
    Op::AddLine {
        kind: "lyric".into(),
        at: Position::in_song(0),
        text: text.into(),
    }
}

fn journal(bundle: &Path) -> PathBuf {
    bundle.join("journal/edits.log")
}

/// A checkpointed song with `journaled` edits after it that only the journal
/// holds. Returns the state (song, undo steps) after each journal record.
fn journaled(t: &Temp) -> (PathBuf, Vec<(Song, usize)>) {
    let mut p = Project::create(t.song(), "x").expect("create");
    p.apply("base", &[line("base")]).expect("edit");
    p.checkpoint(WAIT).expect("checkpoint");
    let mut states = vec![(p.song().clone(), p.undo_steps())];
    let bass = p.song().parts[4].id;
    for i in 0..8 {
        match i {
            3 => {
                p.undo().expect("undo");
            }
            4 => {
                p.redo().expect("redo");
            }
            5 | 6 => {
                let level = Op::SetLevel {
                    part: bass,
                    centi_db: -i,
                };
                p.drag("bass", "Bass level changed", &[level])
                    .expect("drag");
            }
            _ => {
                p.apply("Lyric added", &[line(format!("line {i}"))])
                    .expect("edit");
            }
        }
        states.push((p.song().clone(), p.undo_steps()));
    }
    p.flush(WAIT).expect("saved");
    let crashed = t.0.join("Crashed.songproj");
    copy_tree(&t.song(), &crashed);
    (crashed, states)
}

#[test]
fn truncating_the_journal_at_every_byte_keeps_every_whole_record() {
    let t = Temp::new("truncate");
    let (crashed, states) = journaled(&t);
    let whole = fs::read(journal(&crashed)).expect("journal");
    assert_eq!(whole.iter().filter(|&&b| b == b'\n').count(), states.len());
    let work = t.0.join("Cut.songproj");
    for cut in 0..=whole.len() {
        copy_tree(&crashed, &work);
        fs::write(journal(&work), &whole[..cut]).expect("cut");
        let ends = whole[..cut].iter().filter(|&&b| b == b'\n').count();
        let records = ends.saturating_sub(1);
        let (song, steps) = &states[records];
        let torn = cut > 0 && whole[cut - 1] != b'\n';

        // Recovery itself, read only, at every byte.
        let seen = inspect(&work).unwrap_or_else(|e| panic!("cut {cut}: {e}"));
        assert_eq!(&seen.document.song, song, "cut {cut}");
        assert_eq!(seen.undo_steps, *steps, "cut {cut}");
        // A cut inside a record drops it and says so; nothing else.
        if ends > 0 {
            assert_eq!(!seen.report.problems.is_empty(), torn, "cut {cut}");
        }

        // Repairing and carrying on: beside every record boundary and at a
        // spread of other places, to keep slow-syncing disks quick.
        let beside = [cut.wrapping_sub(1), cut, cut + 1]
            .iter()
            .any(|&i| whole.get(i) == Some(&b'\n'));
        if beside || cut % 41 == 0 {
            let mut p = Project::open(&work).unwrap_or_else(|e| panic!("cut {cut}: {e}"));
            assert_eq!(p.song(), song, "cut {cut}");
            assert_eq!(p.status(), SaveStatus::Saved);
            let edit = p.apply("after", &[line("after")]).expect("edit");
            p.wait_saved(edit.seq, WAIT).expect("saved");
            drop(p);
            let p = Project::open(&work).expect("reopen");
            assert!(p.report().problems.is_empty(), "cut {cut}");
            assert_eq!(p.song().lines.len(), song.lines.len() + 1);
        }
    }
}

#[test]
fn a_damaged_record_keeps_what_came_before_and_preserves_the_file() {
    let t = Temp::new("middle");
    let (crashed, states) = journaled(&t);
    let whole = fs::read(journal(&crashed)).expect("journal");
    let starts: Vec<usize> = (0..whole.len())
        .filter(|&i| i == 0 || whole[i - 1] == b'\n')
        .collect();
    let work = t.0.join("Bad.songproj");
    // Every record but the header, the last one included.
    for record in 1..starts.len() {
        copy_tree(&crashed, &work);
        let mut bytes = whole.clone();
        bytes[starts[record] + 20] ^= 0x40;
        fs::write(journal(&work), &bytes).expect("damage");

        let seen = inspect(&work).expect("inspect");
        assert!(!seen.report.problems.is_empty());
        assert_eq!(fs::read(journal(&work)).expect("read"), bytes, "read only");

        let p = Project::open(&work).expect("open");
        assert_eq!(p.song(), &states[record - 1].0, "record {record}");
        let said = p.report().problems.join("\n");
        assert!(
            said.contains(&format!("damaged at record {record}")),
            "{said}"
        );
        let kept = work.join("journal/edits.log.damaged-1");
        assert_eq!(fs::read(kept).expect("kept"), bytes);
        drop(p);
        let p = Project::open(&work).expect("reopen");
        assert!(p.report().problems.is_empty(), "{:?}", p.report());
        assert_eq!(p.song(), &states[record - 1].0);
    }
}

#[test]
fn a_song_opens_without_its_journal_or_history() {
    let t = Temp::new("nohistory");
    let mut p = Project::create(t.song(), "x").expect("create");
    p.apply("one", &[line("one")]).expect("edit");
    let song = p.song().clone();
    p.close(WAIT).expect("close");

    fs::write(t.song().join("journal/history.json"), b"{ not json").expect("damage");
    let p = Project::open(t.song()).expect("open");
    assert_eq!((p.song(), p.undo_steps()), (&song, 0));
    assert!(!p.report().problems.is_empty());
    assert!(t.song().join("journal/history.json.damaged-1").is_file());
    drop(p);

    fs::remove_dir_all(t.song().join("journal")).expect("remove");
    let p = Project::open(t.song()).expect("open");
    assert_eq!((p.song(), p.undo_steps()), (&song, 0));
    assert!(p.report().problems.is_empty());
}

/// As after `git checkout` of an older `project.json`: the journal and the
/// history belong to another state, and must not be applied to this one.
#[test]
fn a_journal_from_another_project_file_is_set_aside() {
    let t = Temp::new("foreign");
    let (crashed, states) = journaled(&t);
    let project = crashed.join("project.json");
    let text = fs::read_to_string(&project).expect("read");
    fs::write(&project, text.replace("\"base\"", "\"hand edited\"")).expect("edit");
    let p = Project::open(&crashed).expect("open");
    assert_eq!(p.song().lines[0].text, "hand edited");
    assert_eq!(p.song().lines.len(), states[0].0.lines.len());
    assert_eq!(p.undo_steps(), 0);
    assert!(crashed.join("journal/edits.log.damaged-1").is_file());
    assert!(crashed.join("journal/history.json.damaged-1").is_file());
}

fn hook(f: impl Fn(Step) -> io::Result<()> + Send + Sync + 'static) -> Option<Hook> {
    Some(Arc::new(f))
}

fn with_hook(hook: Option<Hook>) -> Options {
    Options {
        hook,
        ..Options::default()
    }
}

const CHECKPOINT_STEPS: [Step; 7] = [
    Step::HistoryWrite,
    Step::ProjectWrite,
    Step::JournalWriteNew,
    Step::HistoryRename,
    Step::ProjectRename,
    Step::BundleSync,
    Step::JournalRename,
];

#[test]
fn a_stop_between_any_two_checkpoint_steps_loses_nothing() {
    let t = Temp::new("steps");
    let armed = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (bundle, copies) = (t.song(), t.0.clone());
    let observer = {
        let (armed, seen) = (Arc::clone(&armed), Arc::clone(&seen));
        hook(move |step| {
            if armed.load(Ordering::SeqCst) {
                let mut seen = seen.lock().expect("lock");
                copy_tree(&bundle, &copies.join(format!("{}.songproj", seen.len())));
                seen.push(step);
            }
            Ok(())
        })
    };
    let mut p = Project::create_with(t.song(), "x", with_hook(observer)).expect("create");
    for i in 0..3 {
        p.apply("edit", &[line(format!("{i}"))]).expect("edit");
    }
    p.undo().expect("undo");
    p.flush(WAIT).expect("saved");
    armed.store(true, Ordering::SeqCst);
    p.checkpoint(WAIT).expect("checkpoint");
    armed.store(false, Ordering::SeqCst);

    let steps = seen.lock().expect("lock").clone();
    assert_eq!(steps, CHECKPOINT_STEPS);
    for (n, step) in steps.iter().enumerate() {
        let copy = t.0.join(format!("{n}.songproj"));
        // A temporary file caught half written.
        for name in ["project.json.tmp", "journal/history.json.tmp"] {
            fs::write(copy.join(name), b"{\"half").expect("tmp");
        }
        let recovered = Project::open(&copy).expect("open");
        assert_eq!(recovered.song(), p.song(), "{step:?}");
        assert!(
            recovered.report().problems.is_empty(),
            "{step:?}: {:?}",
            recovered.report()
        );
        assert_eq!(
            (recovered.undo_steps(), recovered.redo_steps()),
            (2, 1),
            "{step:?}"
        );
    }
}

/// A hook that fails `step` with `code` while the flag is set.
fn failing(step: Step, code: i32) -> (Arc<AtomicBool>, Options) {
    let armed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&armed);
    let hook = hook(move |s| {
        if s == step && flag.load(Ordering::SeqCst) {
            Err(io::Error::from_raw_os_error(code))
        } else {
            Ok(())
        }
    });
    (armed, with_hook(hook))
}

#[test]
fn a_full_or_read_only_disk_is_reported_and_keeps_the_last_good_song() {
    let mut steps = CHECKPOINT_STEPS.to_vec();
    steps.extend([Step::JournalWrite, Step::JournalSync]);
    for step in steps {
        for code in [ENOSPC, EROFS] {
            let t = Temp::new("full");
            let (armed, options) = failing(step, code);
            let mut p = Project::create_with(t.song(), "x", options).expect("create");
            p.apply("kept", &[line("kept")]).expect("edit");
            p.flush(WAIT).expect("saved");

            armed.store(true, Ordering::SeqCst);
            let appending = matches!(step, Step::JournalWrite | Step::JournalSync);
            let edit = p.apply("second", &[line("second")]).expect("accepted");
            let failed = if appending {
                p.wait_saved(edit.seq, WAIT)
            } else {
                p.wait_saved(edit.seq, WAIT).expect("journaled");
                p.checkpoint(WAIT)
            };
            assert!(
                matches!(failed, Err(ProjectError::SaveFailed(_))),
                "{step:?}"
            );
            let unsaved = u64::from(appending);
            assert!(
                matches!(p.status(), SaveStatus::Failed { unsaved: n, .. } if n == unsaved),
                "{step:?}: {:?}",
                p.status()
            );
            // No more edits pile up in memory only.
            for refused in [p.apply("x", &[line("x")]).map(Some), p.undo()] {
                assert!(matches!(refused, Err(ProjectError::SaveFailed(_))));
            }
            assert!(p.flush(WAIT).is_err());

            // What a restart would find now: every edit reported saved.
            let copy = t.0.join("Copy.songproj");
            copy_tree(&t.song(), &copy);
            let found = inspect(&copy).expect("readable").document.song;
            assert!(found.lines.iter().any(|l| l.text == "kept"), "{step:?}");
            if !appending {
                assert_eq!(&found, p.song(), "{step:?}");
            }

            let writing = matches!(
                step,
                Step::HistoryWrite | Step::ProjectWrite | Step::JournalWriteNew
            );
            if writing {
                let found = inspect(&copy).expect("readable");
                assert!(
                    found.report.problems.is_empty(),
                    "{step:?}: {:?}",
                    found.report
                );
                assert_eq!(found.undo_steps, 2, "{step:?}");
            }
            // A retry rewrites everything, so it needs the step that failed
            // unless that was only the journal append.
            if !appending {
                assert!(p.retry(WAIT).is_err(), "{step:?}: still failing");
            }
            armed.store(false, Ordering::SeqCst);
            p.retry(WAIT).expect("space again");
            assert_eq!(p.status(), SaveStatus::Saved);
            p.apply("third", &[line("third")]).expect("edit");
            p.flush(WAIT).expect("saved");
            let song = p.song().clone();
            drop(p);
            let p = Project::open(t.song()).expect("reopen");
            assert_eq!(p.song(), &song, "{step:?}");
            assert!(p.report().problems.is_empty(), "{:?}", p.report());
        }
    }
}

#[test]
fn a_song_that_cannot_be_rewritten_on_open_takes_no_edits() {
    let t = Temp::new("openfull");
    let (crashed, states) = journaled(&t);
    let (armed, options) = failing(Step::ProjectWrite, ENOSPC);
    armed.store(true, Ordering::SeqCst);
    let mut p = Project::open_with(&crashed, options.clone()).expect("readable");
    assert_eq!(p.song(), &states.last().expect("state").0);
    assert!(matches!(p.status(), SaveStatus::Failed { .. }));
    assert!(p.apply("x", &[line("x")]).is_err());
    drop(p);
    armed.store(false, Ordering::SeqCst);
    let p = Project::open_with(&crashed, options).expect("open");
    assert_eq!(p.song(), &states.last().expect("state").0);
    assert_eq!(p.status(), SaveStatus::Saved);
}

#[test]
fn a_really_read_only_bundle_is_refused_and_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let t = Temp::new("readonly");
    Project::create(t.song(), "x").expect("create");
    let mode = |m| {
        for dir in ["", "journal", "Audio"] {
            let path = t.song().join(dir);
            fs::set_permissions(path, fs::Permissions::from_mode(m)).expect("chmod");
        }
    };
    fs::remove_file(t.song().join(".lock")).expect("lock");
    mode(0o500);
    if fs::write(t.song().join("probe"), b"").is_ok() {
        // Root ignores permissions; the injected EROFS test covers this.
        mode(0o700);
        eprintln!("skipped: permissions do not restrict this user");
        return;
    }
    let before = snapshot(&t.song());
    assert!(matches!(Project::open(t.song()), Err(ProjectError::Io(..))));
    assert_eq!(snapshot(&t.song()), before);
    assert!(inspect(t.song()).is_ok());
    mode(0o700);
}

#[test]
fn a_stuck_disk_leaves_the_edit_reported_as_saving() {
    let t = Temp::new("stuck");
    let (release, blocked) = mpsc::channel::<()>();
    let blocked = Mutex::new(blocked);
    let armed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&armed);
    let hook = hook(move |s| {
        if s == Step::JournalSync && flag.load(Ordering::SeqCst) {
            let _ = blocked.lock().expect("lock").recv_timeout(WAIT);
        }
        Ok(())
    });
    let mut p = Project::create_with(t.song(), "x", with_hook(hook)).expect("create");
    armed.store(true, Ordering::SeqCst);
    let edit = p.apply("slow", &[line("slow")]).expect("edit");
    assert!(matches!(
        p.wait_saved(edit.seq, Duration::from_millis(50)),
        Err(ProjectError::Timeout)
    ));
    assert_eq!(p.status(), SaveStatus::Saving { pending: 1 });
    // Editing does not wait for the disk.
    p.apply("more", &[line("more")]).expect("edit");
    armed.store(false, Ordering::SeqCst);
    release.send(()).expect("release");
    p.flush(WAIT).expect("saved");
    assert_eq!(p.status(), SaveStatus::Saved);
}

/// Every crash point of taking a recording in, by link and by copy.
#[test]
fn a_stop_during_adoption_never_loses_the_take() {
    for copy_instead in [false, true] {
        let t = Temp::new("adopt");
        let home = t.0.join("home");
        fs::create_dir(&home).expect("home");
        let source = home.join("Take.wav");
        wav(&source, 500);
        let audio = fs::read(&source).expect("read");

        let armed = Arc::new(AtomicBool::new(false));
        let states = Arc::new(Mutex::new(Vec::new()));
        let observer = {
            let (armed, states) = (Arc::clone(&armed), Arc::clone(&states));
            let (from, to) = (t.0.clone(), t.0.join("crashes"));
            hook(move |step| {
                if armed.load(Ordering::SeqCst) {
                    let mut states = states.lock().expect("lock");
                    let dir = to.join(format!("{}", states.len()));
                    copy_tree(&from.join("home"), &dir.join("home"));
                    copy_tree(&from.join("Name.songproj"), &dir.join("Name.songproj"));
                    states.push(step);
                    // Refusing the link forces the copy, as across volumes.
                    if copy_instead && step == Step::AudioLink {
                        return Err(io::Error::from_raw_os_error(18));
                    }
                }
                Ok(())
            })
        };
        let mut p = Project::create_with(t.song(), "x", with_hook(observer)).expect("create");
        armed.store(true, Ordering::SeqCst);
        let take = p.adopt_take(&source, "Take 1", WAIT).expect("adopt");
        armed.store(false, Ordering::SeqCst);
        assert_eq!(p.song().take(take).expect("take").file, "Audio/Take.wav");
        assert_eq!(source.exists(), copy_instead, "moved within a volume");
        assert_eq!(
            fs::read(t.song().join("Audio/Take.wav")).expect("read"),
            audio
        );

        let states = states.lock().expect("lock").clone();
        assert!(states.len() >= 3, "{states:?}");
        for (n, step) in states.iter().enumerate() {
            let dir = t.0.join(format!("crashes/{n}"));
            let p = Project::open(dir.join("Name.songproj")).expect("open");
            let pooled = dir.join("Name.songproj/Audio/Take.wav");
            let kept = [dir.join("home/Take.wav"), pooled.clone()]
                .iter()
                .any(|f| fs::read(f).is_ok_and(|b| b == audio));
            assert!(kept, "{step:?}: the recording is gone");
            let report = p.report();
            assert!(report.missing_audio.is_empty(), "{step:?}: {report:?}");
            if p.song().takes.is_empty() {
                let listed = report.unreferenced_audio == ["Audio/Take.wav"];
                assert_eq!(listed, pooled.exists(), "{step:?}: {report:?}");
            }
        }
    }
}

#[test]
fn adoption_never_overwrites_and_offers_what_was_left_behind() {
    let t = Temp::new("pool");
    let mut p = Project::create(t.song(), "x").expect("create");
    for (i, frames) in [100, 200, 300].into_iter().enumerate() {
        let source = t.0.join("Take.wav");
        wav(&source, frames);
        let take = p.adopt_take(&source, "Take", WAIT).expect("adopt");
        let file = p.song().take(take).expect("take").file.clone();
        let expected = ["Audio/Take.wav", "Audio/Take-2.wav", "Audio/Take-3.wav"];
        assert_eq!(file, expected[i]);
        assert_eq!(p.song().take(take).expect("take").frames, frames as u64);
    }
    // A take finished just before a crash, and one that has gone.
    wav(&t.song().join("Audio/Late.wav"), 50);
    fs::rename(t.song().join("Audio/Take-2.wav"), t.0.join("gone.wav")).expect("move");
    drop(p);
    let mut p = Project::open(t.song()).expect("open");
    assert_eq!(p.report().unreferenced_audio, ["Audio/Late.wav"]);
    assert_eq!(p.report().missing_audio, ["Audio/Take-2.wav"]);
    p.adopt_take(t.song().join("Audio/Late.wav"), "Recovered", WAIT)
        .expect("offer");
    assert!(p.report().unreferenced_audio.is_empty());
    assert!(p
        .adopt_take(t.song().join("Audio/Late.wav"), "Again", WAIT)
        .is_err());

    // A recording inside another song is copied, never taken from it.
    let other = t.0.join("Other.songproj");
    let mut q = Project::create(&other, "other").expect("create");
    q.adopt_take(t.song().join("Audio/Take.wav"), "Borrowed", WAIT)
        .expect("borrow");
    assert!(t.song().join("Audio/Take.wav").is_file());
}

// ---- real processes -------------------------------------------------------

const CHILD: &str = "TONEWOOD_CHILD_SONG";
const CHILD_MODE: &str = "TONEWOOD_CHILD_MODE";

fn say(text: &str) {
    // Bypasses the test harness's capture.
    let mut out = io::stdout().lock();
    writeln!(out, "{text}")
        .and_then(|()| out.flush())
        .expect("say");
}

/// Not a test of its own: the other process of the tests below.
#[test]
fn child_process() {
    let Ok(song) = std::env::var(CHILD) else {
        return;
    };
    let mode = std::env::var(CHILD_MODE).unwrap_or_default();
    let options = Options {
        // Checkpoints often, so some kills land inside one.
        checkpoint_records: 7,
        history_limit: 20,
        ..Options::default()
    };
    let mut p = match Project::open_with(&song, options) {
        Ok(p) => p,
        Err(ProjectError::Locked) => return say("locked"),
        Err(e) => panic!("child: {e}"),
    };
    say("open");
    if mode == "hold" {
        std::thread::sleep(WAIT);
        return;
    }
    let bass = p.song().parts[4].id;
    let mut n = p.song().lines.len();
    loop {
        p.apply("Lyric added", &[line(format!("{n}"))])
            .expect("edit");
        n += 1;
        if n % 5 == 0 {
            p.undo().expect("undo");
            p.redo().expect("redo");
        }
        if n % 3 == 0 {
            let level = Op::SetLevel {
                part: bass,
                centi_db: -((n % 600) as i32),
            };
            p.drag("bass", "Bass level changed", &[level])
                .expect("drag");
        }
        p.flush(WAIT).expect("saved");
        say(&format!("saved {n}"));
    }
}

/// A child process with its output arriving on a channel.
struct Other {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Other {
    fn start(song: &Path, mode: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().expect("exe"))
            .args([
                "child_process",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, song)
            .env(CHILD_MODE, mode)
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn");
        let out = BufReader::new(child.stdout.take().expect("stdout"));
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for text in out.lines().map_while(Result::ok) {
                if send.send(text).is_err() {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    /// The next line holding `word`, from the word on. The harness may print
    /// its own text on the same line.
    fn expect(&self, word: &str) -> String {
        loop {
            let text = self.lines.recv_timeout(WAIT).expect("the child stalled");
            if let Some(at) = text.find(word) {
                return text[at..].to_string();
            }
        }
    }

    /// SIGKILL, then the edits it managed to report.
    fn kill(mut self) -> Vec<String> {
        self.child.kill().expect("kill");
        self.child.wait().expect("wait");
        let mut rest = Vec::new();
        while let Ok(text) = self.lines.recv_timeout(WAIT) {
            rest.push(text);
        }
        rest
    }
}

fn saved_count(text: &str) -> Option<usize> {
    text.strip_prefix("saved ")?.parse().ok()
}

#[test]
fn every_edit_reported_saved_survives_sigkill() {
    let iterations: u64 = std::env::var("TONEWOOD_KILL_ITERATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(15);
    let t = Temp::new("kill");
    drop(Project::create(t.song(), "x").expect("create"));
    let mut rng = Rng(0x5eed);
    let mut reported = 0;
    let mut recoveries = 0;
    for i in 0..iterations {
        // Start over now and then, so iterations stay quick.
        if i % 25 == 24 {
            fs::remove_dir_all(t.song()).expect("remove");
            drop(Project::create(t.song(), "x").expect("create"));
            reported = 0;
        }
        let other = Other::start(&t.song(), "edit");
        other.expect("open");
        let wait = Duration::from_micros(rng.below(60_000) as u64);
        if i % 4 == 0 {
            reported = saved_count(&other.expect("saved ")).expect("count");
        }
        std::thread::sleep(wait);
        for text in other.kill() {
            if let Some(n) = text.find("saved ").and_then(|at| saved_count(&text[at..])) {
                reported = reported.max(n);
            }
        }

        let p = Project::open(t.song()).unwrap_or_else(|e| panic!("iteration {i}: {e}"));
        let texts: Vec<_> = p.song().lines.iter().map(|l| l.text.clone()).collect();
        // All reported edits, in order, perhaps with some not yet reported.
        assert!(texts.len() >= reported, "iteration {i}: lost an edit");
        // The kill may land between an undo and its redo.
        let expected: Vec<_> = (0..texts.len()).map(|n| n.to_string()).collect();
        assert_eq!(texts, expected, "iteration {i}");
        assert_eq!(p.status(), SaveStatus::Saved);
        // Only a torn last record may be mentioned.
        for problem in &p.report().problems {
            assert!(problem.contains("unfinished last record"), "{problem}");
        }
        recoveries += u64::from(p.report().recovered_edits > 0);
        reported = texts.len();
    }
    eprintln!("{iterations} kills, {recoveries} of them recovered from the journal");
}

#[test]
fn one_writer_at_a_time_and_a_killed_one_does_not_block() {
    let t = Temp::new("lock");
    let p = Project::create(t.song(), "x").expect("create");
    assert!(matches!(Project::open(t.song()), Err(ProjectError::Locked)));
    let second = Other::start(&t.song(), "edit");
    second.expect("locked");
    second.kill();
    drop(p);

    let holder = Other::start(&t.song(), "hold");
    holder.expect("open");
    assert!(matches!(Project::open(t.song()), Err(ProjectError::Locked)));
    assert!(inspect(t.song()).expect("still readable").in_use);
    holder.kill();
    assert!(t.song().join(".lock").exists(), "the file stays");
    assert!(!inspect(t.song()).expect("read").in_use);
    Project::open(t.song()).expect("not stale");
}

/// A child holds copies of this process's files from its fork until its exec.
/// One of those must not keep the lock that a look at the song takes.
#[cfg(unix)]
#[test]
fn a_look_while_a_child_is_starting_does_not_keep_the_song_locked() {
    use std::os::unix::process::CommandExt;

    let t = Temp::new("look-fork");
    Project::create(t.song(), "x")
        .expect("create")
        .close(WAIT)
        .expect("close");
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    let mut child = Command::new("true");
                    // SAFETY: sleeping is all it does between fork and exec.
                    unsafe {
                        child.pre_exec(|| {
                            std::thread::sleep(Duration::from_millis(3));
                            Ok(())
                        })
                    };
                    child.status().expect("child");
                }
            });
        }
        let refused = (0..1500).find_map(|i| {
            inspect(t.song()).expect("inspect");
            let opened = Project::open(t.song()).and_then(|p| p.close(WAIT));
            opened.err().map(|e| format!("look {i}: {e}"))
        });
        done.store(true, Ordering::Relaxed);
        assert_eq!(refused, None);
    });
}
