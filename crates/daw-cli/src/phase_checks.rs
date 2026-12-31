//! P2.2 headless coverage of whether two microphones add up, from a song saved
//! and reopened, against what a render of them measures.

use std::path::Path;

use tonewood_dsp::{compute_null_report, PhaseReport, PhaseVerdict, DEFAULT_NULL_GATE_DBFS};
use tonewood_playback::phase_check;
use tonewood_project::{Op, Position, Project, Song};

use crate::graph_checks::GraphCheck;
use crate::playback_checks::{add_clip, new_song, noise, open, render, saved, take};
use crate::project_checks::{ensure, run, text, Outcome};

const FRAMES: usize = 150_000;

/// A part with two lanes, each with its own recording.
fn two_lanes(dir: &Path, audio: [Vec<f32>; 2]) -> Result<Song, String> {
    let (mut p, _) = new_song(dir)?;
    let part = p.song().parts[1].id;
    for (name, audio) in ["Neck", "Body"].into_iter().zip(audio) {
        let t = take(&mut p, name, &[audio])?;
        let lane = p.document().next_id;
        let name = name.to_string();
        p.apply("Lane", &[Op::AddLane { part, name }])
            .map_err(text)?;
        let mut clip = add_clip(part, t, Position::in_song(0), FRAMES as u64);
        if let Op::AddClip { lane: on, .. } = &mut clip {
            *on = Some(lane);
        }
        p.apply("Clip", &[clip]).map_err(text)?;
    }
    saved(p)
}

fn report(dir: &Path, song: &Song) -> Result<PhaseReport, String> {
    let check = phase_check(&dir.join("Play.songproj"), song).map_err(text)?;
    ensure(check.problems.is_empty(), "audio was not read")?;
    match &check.pairs[..] {
        [pair] => pair.report.ok_or("too little to tell".to_string()),
        pairs => Err(format!("{} pairs, not 1", pairs.len())),
    }
}

/// The body microphone hears it 44 frames later, and upside down.
fn check_against(dir: &Path) -> Outcome {
    let neck = noise(1, FRAMES);
    let heard = |i: usize| i.checked_sub(44).map_or(0.0, |i| -0.999 * neck[i]);
    let body = (0..FRAMES).map(heard).collect();
    let power = |x: &[f32]| x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
    let alone = power(&neck);
    let song = two_lanes(dir, [neck, body])?;
    let found = report(dir, &song)?;
    let off = (found.late - 44.0).abs();
    ensure(off < 0.01, &format!("{:.3} frames late", found.late))?;
    ensure(
        found.verdict() == PhaseVerdict::TurnOverAndLineUp,
        &format!("{:?}", found.verdict()),
    )?;
    // What the song itself loses.
    let (mut player, mut audio) = open(&dir.join("Play.songproj"), &song, 0)?;
    let [mix, _] = render(&mut player, &mut audio, 512)?;
    let lost = -10.0 * (power(&mix) / (4.0 * alone)).log10();
    let apart = (lost - found.lost_db).abs();
    ensure(
        apart < 0.3,
        &format!("{:.2} dB, not {lost:.2}", found.lost_db),
    )?;
    Ok(format!(
        "44 frames late to {off:.4}, {lost:.2} dB lost in the render, {:.2} dB said",
        found.lost_db
    ))
}

/// The same, put right as the check says and saved.
fn check_remedy(dir: &Path) -> Outcome {
    let neck = noise(1, FRAMES);
    let heard = |i: usize| i.checked_sub(44).map_or(0.0, |i| -neck[i]);
    let body: Vec<f32> = (0..FRAMES).map(heard).collect();
    let bundle = dir.join("Play.songproj");
    let song = two_lanes(dir, [neck.clone(), body])?;
    let check = phase_check(&bundle, &song).map_err(text)?;
    let pair = check.pairs.first().ok_or("nothing compared")?;
    let mut p = Project::open(&bundle).map_err(text)?;
    p.apply("Lined up", &pair.remedy(&song)).map_err(text)?;
    let song = saved(p)?;
    let (mut player, mut audio) = open(&bundle, &song, 0)?;
    let [mix, _] = render(&mut player, &mut audio, 512)?;
    // The last frames of the neck have no counterpart.
    let both = FRAMES - 44;
    let twice: Vec<f32> = neck[..both].iter().map(|x| 2.0 * x).collect();
    let null = compute_null_report(&twice, &mix[..both]);
    ensure(null.passes_gate(DEFAULT_NULL_GATE_DBFS), "no null")?;
    Ok("turned over and 44 frames earlier: exactly twice one microphone".into())
}

fn check_apart(dir: &Path) -> Outcome {
    let song = two_lanes(dir, [noise(1, FRAMES), noise(2, FRAMES)])?;
    let found = report(dir, &song)?;
    ensure(
        found.verdict() == PhaseVerdict::Unrelated,
        &format!("{found:?}"),
    )?;
    Ok(format!("two performances, {:.2} alike", found.alike))
}

pub fn run_phase_checks() -> Vec<GraphCheck> {
    vec![
        run("phase_two_microphones", check_against),
        run("phase_put_right", check_remedy),
        run("phase_two_performances", check_apart),
    ]
}
