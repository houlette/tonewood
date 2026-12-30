//! P6.1 headless coverage of a mix that changes over the song: snapshots,
//! curves, section adjustments and the song fade-out, from a saved song.

use std::path::{Path, PathBuf};

use tonewood_playback::PlayerConfig;
use tonewood_project::model::{CurvePoint, Extra, FadeOut, SnapshotValue, Target};
use tonewood_project::{Id, Op, Position, Project, Song, PPQ};

use crate::graph_checks::GraphCheck;
use crate::playback_checks::{add_clip, new_song, noise, open, render, saved, section, take};
use crate::project_checks::{ensure, run, text, Outcome};

const BAR: i64 = 4 * PPQ;
/// Frames in a bar at 120 BPM and 48 kHz, and in a section's ramp.
const BAR_FRAMES: usize = 96_000;
const RAMP: usize = 2400;

/// Three sections of a bar over a take of `audio` on the first part.
fn three_bars(dir: &Path, audio: &[Vec<f32>]) -> Result<(Project, PathBuf, [Id; 3]), String> {
    let (mut p, bundle) = new_song(dir)?;
    let mut sections = [0; 3];
    for (id, name) in sections.iter_mut().zip(["Verse", "Chorus", "Outro"]) {
        *id = section(&mut p, name, BAR)?;
    }
    let t = take(&mut p, "Take", audio)?;
    let part = p.song().parts[0].id;
    let clip = add_clip(part, t, Position::in_song(0), audio[0].len() as u64);
    p.apply("Clip", &[clip]).map_err(text)?;
    Ok((p, bundle, sections))
}

fn point(tick: i64, value: i64) -> CurvePoint {
    CurvePoint {
        tick,
        value,
        extra: Extra::new(),
    }
}

/// -3 dB for the song, -9 dB by a snapshot in the first section, a curve from
/// -6 to 0 dB in the second, and 2 dB less in the first two.
fn automate(p: &mut Project, [verse, chorus, _]: [Id; 3]) -> Result<(), String> {
    let arrangement = p.song().arrangements[0].id;
    let part = p.song().parts[0].id;
    let target = Target::new(Some(part), "level");
    let values = vec![SnapshotValue {
        target: target.clone(),
        value: -900,
        extra: Extra::new(),
    }];
    let name = "Quiet".to_string();
    let made = p
        .apply("Snapshot", &[Op::AddSnapshot { name, values }])
        .map_err(text)?;
    let adjust = |section| Op::SetAdjustment {
        arrangement,
        section,
        target: target.clone(),
        value: Some(-200),
    };
    let ops = [
        Op::SetLevel {
            part,
            centi_db: -300,
        },
        Op::AssignSnapshot {
            arrangement,
            section: verse,
            snapshot: Some(made.created[0]),
        },
        Op::SetCurve {
            arrangement,
            section: Some(chorus),
            target: target.clone(),
            points: vec![point(0, -600), point(BAR, 0)],
        },
        adjust(verse),
        adjust(chorus),
    ];
    p.apply("Automation", &ops).map_err(text)?;
    Ok(())
}

fn rendered(bundle: &Path, song: &Song, block: usize) -> Result<[Vec<f32>; 2], String> {
    let (mut player, mut audio) = open(bundle, song, 0)?;
    ensure(player.notes().is_empty(), "a setting was left out")?;
    render(&mut player, &mut audio, block)
}

fn check_rule(dir: &Path) -> Outcome {
    let (mut p, bundle, sections) = three_bars(dir, &[vec![1.0; 3 * BAR_FRAMES]])?;
    automate(&mut p, sections)?;
    let [out, _] = rendered(&bundle, &saved(p)?, 512)?;
    let db = |frame: usize| 20.0 * f64::from(out[frame]).log10();
    let mut worst = 0.0_f64;
    for (frame, want) in [
        (0, -11.0),
        (BAR_FRAMES - RAMP, -11.0),
        (BAR_FRAMES, -8.0),
        (BAR_FRAMES + BAR_FRAMES / 2, -5.0),
        (2 * BAR_FRAMES, -3.0),
        (3 * BAR_FRAMES - 1, -3.0),
    ] {
        worst = worst.max((db(frame) - want).abs());
    }
    ensure(worst < 1e-4, &format!("{worst} dB off the rule"))?;
    ensure(db(BAR_FRAMES - 1) < -8.0, "early for the downbeat")?;
    let step = out.windows(2).map(|w| (w[1] - w[0]).abs());
    let step = step.fold(0.0, f32::max);
    ensure(step < 0.001, "it clicks")?;
    Ok(format!(
        "snapshot, curve and adjustment within {worst:.6} dB, new sections on the downbeat"
    ))
}

fn check_blocks(dir: &Path) -> Outcome {
    let audio = [noise(1, 3 * BAR_FRAMES), noise(2, 3 * BAR_FRAMES)];
    let (mut p, bundle, sections) = three_bars(dir, &audio)?;
    automate(&mut p, sections)?;
    let song = saved(p)?;
    let whole = rendered(&bundle, &song, 512)?;
    for block in [1, 77, 4096] {
        ensure(rendered(&bundle, &song, block)? == whole, "blocks differ")?;
    }
    let (mut player, mut half) = open(&bundle, &song, 0)?;
    // Into a ramp and into the curve.
    for from in [BAR_FRAMES - RAMP / 2, BAR_FRAMES + 12_345] {
        let to = from + 10_000;
        let mut out = [Vec::new(), Vec::new()];
        player.render(&mut half, from as i64, to as i64, 300, |l, r| {
            out[0].extend_from_slice(l);
            out[1].extend_from_slice(r);
            Ok::<(), String>(())
        })?;
        for (got, want) in out.iter().zip(&whole) {
            ensure(got[..] == want[from..to], "a locate changes the mix")?;
        }
    }
    Ok("bit for bit alike in blocks of 1, 77, 512 and 4096, and from the middle".into())
}

fn check_follows(dir: &Path) -> Outcome {
    let (mut p, bundle, sections) = three_bars(dir, &[vec![1.0; 6 * BAR_FRAMES]])?;
    automate(&mut p, sections)?;
    let before = rendered(&bundle, p.song(), 512)?;
    // The chorus first, then half the tempo.
    let arrangement = p.song().arrangements[0].id;
    let first = Op::MoveSection {
        arrangement,
        section: sections[1],
        to_index: 0,
    };
    p.apply("Move", &[first]).map_err(text)?;
    let moved = rendered(&bundle, p.song(), 512)?;
    let chorus = BAR_FRAMES..2 * BAR_FRAMES - RAMP;
    ensure(
        moved[0][..chorus.len()] == before[0][chorus.clone()],
        "the curve did not move with its section",
    )?;
    p.apply("Tempo", &[Op::SetTempo { milli_bpm: 60_000 }])
        .map_err(text)?;
    let slow = rendered(&bundle, &saved(p)?, 512)?;
    let same = (0..chorus.len()).all(|i| (slow[0][2 * i] - moved[0][i]).abs() < 1e-6);
    ensure(same, "the curve did not follow the tempo")?;
    Ok("a curve moves with its section and stretches with the tempo".into())
}

fn check_fade(dir: &Path) -> Outcome {
    let audio = [noise(3, 3 * BAR_FRAMES), noise(4, 3 * BAR_FRAMES)];
    let (mut p, bundle, _) = three_bars(dir, &audio)?;
    let arrangement = p.song().arrangements[0].id;
    let part = p.song().parts[0].id;
    let far = Op::SetDistance {
        part,
        distance: 600,
    };
    p.apply("Distance", &[far]).map_err(text)?;
    let whole = rendered(&bundle, p.song(), 512)?;
    let fade_out = Some(FadeOut {
        start_ticks_before_end: 2 * BAR,
        end_ticks_before_end: 0,
        shape: "exponential".into(),
        extra: Extra::new(),
    });
    let fade = Op::SetFadeOut {
        arrangement,
        fade_out,
    };
    p.apply("Fade", &[fade]).map_err(text)?;
    let song = saved(p)?;
    let faded = rendered(&bundle, &song, 512)?;
    let end = 3 * BAR_FRAMES;
    ensure(faded[0].len() == end, "the render does not end with it")?;
    ensure(whole[0][end..].iter().any(|&x| x != 0.0), "no room tail")?;
    for (got, want) in faded.iter().zip(&whole) {
        ensure(got[..=BAR_FRAMES] == want[..=BAR_FRAMES], "it starts early")?;
        let near =
            |at: usize, gain: f64| (f64::from(got[at]) - f64::from(want[at]) * gain).abs() < 1e-6;
        let half = (10.0_f64.powf(-1.5) - 0.001) / 0.999;
        ensure(near(2 * BAR_FRAMES, half), "not the documented shape")?;
    }
    // Played on past its end, with clips and the room still sounding before
    // the fade.
    let (mut player, mut half) =
        tonewood_playback::Player::open(&bundle, &song, PlayerConfig::default()).map_err(text)?;
    let mut silent = true;
    let from = end as i64 - 1000;
    let mut at = from;
    player.render(&mut half, from, from + 30_000, 256, |l, r| {
        for (l, r) in l.iter().zip(r) {
            silent &= at < end as i64 || (*l == 0.0 && *r == 0.0);
            at += 1;
        }
        Ok::<(), String>(())
    })?;
    ensure(silent, "something is left after the fade")?;
    Ok("the mix and its room fade to exact silence, where the render ends".into())
}

fn check_null(dir: &Path) -> Outcome {
    let audio = [noise(5, 3 * BAR_FRAMES), noise(6, 3 * BAR_FRAMES)];
    let (mut p, bundle, sections) = three_bars(dir, &audio)?;
    let arrangement = p.song().arrangements[0].id;
    let part = p.song().parts[0].id;
    let adjust = |section, control: &str, value| Op::SetAdjustment {
        arrangement,
        section,
        target: Target::new(Some(part), control),
        value: Some(value),
    };
    let nothing = ["level", "pan", "distance"].map(|c| adjust(sections[1], c, 0));
    p.apply("Nothing", &nothing).map_err(text)?;
    let out = rendered(&bundle, p.song(), 512)?;
    ensure(out[..] == audio[..], "adjusting by 0 changed the take")?;
    p.apply("Pan", &[adjust(sections[1], "pan", 500)])
        .map_err(text)?;
    let out = rendered(&bundle, &saved(p)?, 512)?;
    for (got, want) in out.iter().zip(&audio) {
        for alone in [0..BAR_FRAMES - RAMP, 2 * BAR_FRAMES..3 * BAR_FRAMES] {
            ensure(
                got[alone.clone()] == want[alone],
                "a change in one section is heard in another",
            )?;
        }
    }
    Ok("sections without a change stay bit for bit as recorded".into())
}

pub fn run_automation_checks() -> Vec<GraphCheck> {
    vec![
        run("automation_rule_and_downbeat", check_rule),
        run("automation_block_and_locate", check_blocks),
        run("automation_follows_sections", check_follows),
        run("automation_null", check_null),
        run("song_fade_out", check_fade),
    ]
}
