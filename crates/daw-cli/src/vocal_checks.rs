//! P2.2 headless coverage of the vocal stack, from a song saved and reopened.

use std::path::Path;

use tonewood_playback::{gain_from_centi_db, pan_gains, Player, PlayerConfig, STEP_BACK_CENTI_DB};
use tonewood_project::{Id, Op, Position, Song, Voice};

use crate::graph_checks::GraphCheck;
use crate::playback_checks::{add_clip, new_song, noise, open, render, saved, take};
use crate::project_checks::{ensure, run, text, Outcome};

const FRAMES: usize = 30_000;
const STACK: [(Voice, i32); 6] = [
    (Voice::Lead, 0),
    (Voice::Double, -800),
    (Voice::Double, 800),
    (Voice::High, -500),
    (Voice::Mid, 0),
    (Voice::Low, 500),
];

struct Stack {
    song: Song,
    lanes: Vec<Id>,
    /// What each of the lanes sings.
    sung: Vec<Vec<f32>>,
}

fn stack(dir: &Path) -> Result<Stack, String> {
    let (mut p, _) = new_song(dir)?;
    let part = p.song().parts[0].id;
    let mut sung = Vec::new();
    let mut lanes = Vec::new();
    for (i, (voice, _)) in STACK.into_iter().enumerate() {
        let audio = noise(i as u32 + 1, FRAMES);
        let name = format!("{} {i}", voice.name());
        let t = take(&mut p, &name, std::slice::from_ref(&audio))?;
        let lane = p.document().next_id;
        let voice = Some(voice);
        let ops = [Op::AddLane { part, name }, Op::SetLaneVoice { lane, voice }];
        p.apply("Lane", &ops).map_err(text)?;
        let mut clip = add_clip(part, t, Position::in_song(0), FRAMES as u64);
        if let Op::AddClip { lane: on, .. } = &mut clip {
            *on = Some(lane);
        }
        p.apply("Clip", &[clip]).map_err(text)?;
        sung.push(audio);
        lanes.push(lane);
    }
    let song = saved(p)?;
    Ok(Stack { song, lanes, sung })
}

/// The largest difference from the lanes mixed here with `gains`, in dB.
fn residual(out: &[Vec<f32>; 2], sung: &[Vec<f32>], gains: &[f32]) -> f64 {
    let mut worst = 0.0_f64;
    for (side, out) in out.iter().enumerate() {
        for (i, &got) in out.iter().enumerate() {
            let lanes = sung.iter().zip(STACK).zip(gains);
            let want: f64 = lanes
                .map(|((x, (_, pan)), g)| f64::from(x[i] * (g * pan_gains(pan)[side])))
                .sum();
            worst = worst.max((f64::from(got) - want).abs());
        }
    }
    20.0 * worst.max(1e-12).log10()
}

fn check_places(dir: &Path) -> Outcome {
    let Stack { song, sung, .. } = stack(dir)?;
    let (mut player, mut audio) = open(&dir.join("Play.songproj"), &song, 0)?;
    let db = residual(&render(&mut player, &mut audio, 512)?, &sung, &[1.0; 6]);
    ensure(db < -130.0, &format!("{db:.1} dBFS off"))?;
    Ok(format!("6 voices in place, residual {db:.1} dBFS"))
}

fn check_recording(dir: &Path) -> Outcome {
    let Stack { song, lanes, sung } = stack(dir)?;
    let back = gain_from_centi_db(STEP_BACK_CENTI_DB);
    // The high harmony is being recorded.
    let gains = [1.0, back, back, 1.0, back, back];
    let bundle = dir.join("Play.songproj");
    let config = PlayerConfig {
        recording: Some(lanes[3]),
        ..PlayerConfig::default()
    };
    let (mut player, mut audio) = Player::open(&bundle, &song, config).map_err(text)?;
    let heard = render(&mut player, &mut audio, 512)?;
    let db = residual(&heard, &sung, &gains);
    ensure(db < -130.0, &format!("{db:.1} dBFS off"))?;
    player.set_recording(&song, None);
    let after = render(&mut player, &mut audio, 512)?;
    let (mut player, mut audio) = open(&bundle, &song, 2)?;
    let plain = render(&mut player, &mut audio, 4096)?;
    ensure(after == plain, "something of it was left afterwards")?;
    Ok(format!("4 voices 9 dB back, residual {db:.1} dBFS"))
}

pub fn run_vocal_checks() -> Vec<GraphCheck> {
    vec![
        run("vocal_stack_places", check_places),
        run("vocal_stack_recording", check_recording),
    ]
}
