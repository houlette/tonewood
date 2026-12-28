//! Shared by the integration tests.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::model::{CurvePoint, FadeOut, SnapshotValue};
use tonewood_project::{Id, Op, Position, Project, Target, PPQ};

/// Long enough for a loaded three-core machine; a hang fails the test.
pub const WAIT: Duration = Duration::from_secs(60);

/// A folder removed when dropped.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new(tag: &str) -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tonewood_proj_{tag}_{}_{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }

    pub fn song(&self) -> PathBuf {
        self.0.join("Name.songproj")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Copies a bundle as it is on disk now: what a crash at this moment leaves.
pub fn copy_tree(from: &Path, to: &Path) {
    let _ = fs::remove_dir_all(to);
    fs::create_dir_all(to).expect("dir");
    for entry in fs::read_dir(from).expect("read") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// Every file of a bundle with its bytes.
pub fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).expect("read") {
        let entry = entry.expect("entry");
        if entry.file_type().expect("type").is_dir() {
            out.extend(self::snapshot(&entry.path()));
        } else {
            out.push((entry.path(), fs::read(entry.path()).expect("read")));
        }
    }
    out.sort();
    out
}

pub fn wav(path: &Path, frames: usize) {
    let audio: Vec<f32> = (0..frames).map(|i| (i as f32 * 0.1).sin() * 0.2).collect();
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Pcm24);
    write_bwf_wav(path, &spec, &[&audio]).expect("wav");
}

pub fn one(project: &mut Project, op: Op) -> Id {
    project.apply("edit", &[op]).expect("apply").created[0]
}

/// Ids of the objects in [`fill`].
pub struct Ids {
    pub arrangement: Id,
    pub verse: Id,
    pub chorus: Id,
    pub vocals: Id,
    pub lead: Id,
    pub take: Id,
    pub clip: Id,
}

/// Puts one of everything into a new song.
pub fn fill(p: &mut Project, dir: &Path) -> Ids {
    let arrangement = p.song().arrangements[0].id;
    let vocals = p.song().parts[0].id;
    let section = |name: &str, index, bars: i64, time_signature| Op::AddSection {
        arrangement,
        index,
        name: name.into(),
        length_ticks: bars * 4 * PPQ,
        time_signature,
    };
    let verse = one(p, section("Verse", 0, 8, None));
    let chorus = one(p, section("Chorus", 1, 8, None));
    one(p, section("Turnaround", 2, 1, Some((2, 4))));
    let lead = one(
        p,
        Op::AddLane {
            part: vocals,
            name: "Lead".into(),
        },
    );
    let source = dir.join("take one.wav");
    wav(&source, 4800);
    let take = p.adopt_take(&source, "Take 1", WAIT).expect("adopt");
    let clip = one(
        p,
        Op::AddClip {
            part: vocals,
            lane: Some(lead),
            take,
            at: Position::in_section(verse, -PPQ),
            source_offset_frames: 100,
            length_frames: 4000,
        },
    );
    one(
        p,
        Op::AddLine {
            kind: "chord".into(),
            at: Position::in_section(verse, 0),
            text: "G".into(),
        },
    );
    one(
        p,
        Op::AddLine {
            kind: "lyric".into(),
            at: Position::in_song(5 * PPQ),
            text: "Down by the water".into(),
        },
    );
    let level = Target::new(Some(vocals), "level");
    let wide = one(
        p,
        Op::AddSnapshot {
            name: "Wide Chorus".into(),
            values: vec![SnapshotValue {
                target: level.clone(),
                value: -200,
                extra: Default::default(),
            }],
        },
    );
    one(
        p,
        Op::AssignSnapshot {
            arrangement,
            section: chorus,
            snapshot: Some(wide),
        },
    );
    one(
        p,
        Op::SetAdjustment {
            arrangement,
            section: verse,
            target: level.clone(),
            value: Some(-200),
        },
    );
    let points = [(0, 0), (PPQ, -300)].map(|(tick, value)| CurvePoint {
        tick,
        value,
        extra: Default::default(),
    });
    one(
        p,
        Op::SetCurve {
            arrangement,
            section: Some(verse),
            target: level,
            points: points.to_vec(),
        },
    );
    p.apply(
        "set up",
        &[
            Op::SetFadeOut {
                arrangement,
                fade_out: Some(FadeOut {
                    start_ticks_before_end: 8 * PPQ,
                    end_ticks_before_end: 0,
                    shape: "exponential".into(),
                    extra: Default::default(),
                }),
            },
            Op::SetBadges {
                part: vocals,
                tuning: Some("Open G".into()),
                capo: Some(2),
                pickup: Some("Neck".into()),
                mic: Some("SM7B".into()),
            },
        ],
    )
    .expect("apply");
    p.flush(WAIT).expect("saved");
    Ids {
        arrangement,
        verse,
        chorus,
        vocals,
        lead,
        take,
        clip,
    }
}

/// A small seeded generator (xorshift64*).
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.below(items.len())])
    }
}
