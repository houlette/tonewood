//! P4.3 headless coverage of effects in songs: put in with the edits the app
//! will use, saved, reopened and rendered.

use std::path::{Path, PathBuf};

use tonewood_dsp::{
    Amp, AmpSettings, ChannelReverb, Character, Compressor, ModKind, ModRate, Modulation,
    ModulationSettings, NoteFeel, NoteLength, ReverbKind, SampleRate,
};
use tonewood_project::effects::Settings;
use tonewood_project::{EffectKind, Id, Op, Position, Project};

use crate::graph_checks::GraphCheck;
use crate::playback_checks::{add_clip, new_song, noise, open, render, saved, take};
use crate::project_checks::{ensure, run, text, Outcome};

const RATE: SampleRate = SampleRate::Hz48000;
const FRAMES: usize = 60_000;

/// `audio` on the first two parts.
fn two_parts(dir: &Path, audio: &[Vec<f32>]) -> Result<(Project, PathBuf, [Id; 2]), String> {
    let (mut p, bundle) = new_song(dir)?;
    let t = take(&mut p, "Take", audio)?;
    let parts = [p.song().parts[0].id, p.song().parts[1].id];
    let clips = parts.map(|part| add_clip(part, t, Position::in_song(0), audio[0].len() as u64));
    p.apply("Clips", &clips).map_err(text)?;
    Ok((p, bundle, parts))
}

/// Puts an effect last. An EQ gets one band that does something.
fn add(p: &mut Project, owner: Id, kind: EffectKind, blend: i32) -> Result<Id, String> {
    let settings = Settings::new();
    let op = Op::AddEffect {
        owner,
        index: None,
        kind,
        settings,
    };
    let effect = p.apply("Effect", &[op]).map_err(text)?.created[0];
    let mut ops = vec![Op::SetEffectBlend { effect, blend }];
    if kind.bands() > 0 {
        ops.push(Op::SetEffect {
            effect,
            band: Some(0),
            settings: Settings::from([("gain_centi_db".to_string(), 600.into())]),
        });
    }
    p.apply("Set", &ops).map_err(text)?;
    Ok(effect)
}

fn rendered(bundle: &Path, p: &Project, block: usize) -> Result<[Vec<f32>; 2], String> {
    let (mut player, mut audio) = open(bundle, p.song(), 0)?;
    ensure(player.notes().is_empty(), "an effect was left out")?;
    render(&mut player, &mut audio, block)
}

fn check_null(dir: &Path) -> Outcome {
    let audio = [noise(1, FRAMES), noise(2, FRAMES)];
    let (mut p, bundle, parts) = two_parts(dir, &audio)?;
    let dry = rendered(&bundle, &p, 512)?;
    let mut effects = Vec::new();
    for (i, kind) in EffectKind::ALL.into_iter().enumerate() {
        effects.push(add(&mut p, parts[i % 2], kind, 1000)?);
    }
    let mut off = |bypass, blend| -> Result<bool, String> {
        for &effect in &effects {
            let ops = [
                Op::SetEffectBypass { effect, bypass },
                Op::SetEffectBlend { effect, blend },
            ];
            p.apply("Off", &ops).map_err(text)?;
        }
        Ok(rendered(&bundle, &p, 512)? == dry)
    };
    ensure(!off(false, 1000)?, "the effects are not heard")?;
    ensure(off(true, 1000)?, "bypassed effects changed the song")?;
    ensure(off(false, 0)?, "effects with no blend changed the song")?;
    Ok("all thirteen bypassed, or with 0% blend, leave the song bit for bit".into())
}

fn check_alignment(dir: &Path) -> Outcome {
    let mut click = vec![0.0_f32; 10_000];
    click[5000] = 0.25;
    let (mut p, bundle, parts) = two_parts(dir, &[click])?;
    for i in 0..5 {
        let kind = [EffectKind::Saturation, EffectKind::Amp][i % 2];
        add(&mut p, parts[0], kind, 0)?;
    }
    add(&mut p, parts[1], EffectKind::Saturation, 0)?;
    let [left, _] = rendered(&bundle, &p, 512)?;
    for (i, &x) in left.iter().enumerate() {
        let want = if i == 5000 { 0.5 } else { 0.0 };
        ensure(x == want, &format!("{x} at frame {i}"))?;
    }
    Ok("a click through 155 and 31 frames of latency lands on its frame, 0 off".into())
}

fn check_processors(dir: &Path) -> Outcome {
    let audio = [noise(3, FRAMES), noise(4, FRAMES)];
    let (mut p, bundle) = new_song(dir)?;
    let t = take(&mut p, "Take", &audio)?;
    let part = p.song().parts[0].id;
    let clip = add_clip(part, t, Position::in_song(0), FRAMES as u64);
    p.apply("Clip", &[clip]).map_err(text)?;
    add(&mut p, part, EffectKind::Compressor, 1000)?;
    add(&mut p, part, EffectKind::Reverb, 250)?;
    let song = saved(p)?;
    let (mut player, mut half) = open(&bundle, &song, 0)?;
    let got = render(&mut player, &mut half, 512)?;
    let [mut left, mut right] = audio;
    left.resize(got[0].len(), 0.0);
    right.resize(got[0].len(), 0.0);
    Compressor::new(RATE, Character::Vca.starting_point()).process(&mut left, &mut right);
    ChannelReverb::new(RATE, ReverbKind::Plate.starting_point()).process(&mut left, &mut right);
    ensure(got == [left, right], "not what the processors make of it")?;
    let tail = got[0].len() - FRAMES;
    ensure(tail > 48_000, "the reverb is cut off")?;
    Ok(format!(
        "a saved compressor and reverb are bit for bit the processors', with {:.1} s of tail",
        tail as f64 / RATE.as_f64()
    ))
}

fn check_blocks(dir: &Path) -> Outcome {
    let audio = [noise(5, FRAMES), noise(6, FRAMES)];
    let (mut p, bundle, parts) = two_parts(dir, &audio)?;
    for part in parts {
        for kind in EffectKind::ALL {
            add(&mut p, part, kind, 600)?;
        }
    }
    let want = rendered(&bundle, &p, 512)?;
    for block in [77, 4096] {
        ensure(rendered(&bundle, &p, block)? == want, "blocks differ")?;
    }
    let song = saved(p)?;
    let (mut player, mut half) = open(&bundle, &song, 2)?;
    let first = render(&mut player, &mut half, 512)?;
    let second = render(&mut player, &mut half, 512)?;
    ensure(first == want, "workers change it")?;
    ensure(second == want, "a second render differs")?;
    Ok("26 effects alike in blocks of 77, 512 and 4096, on workers and twice over".into())
}

fn check_live_edits(dir: &Path) -> Outcome {
    let step = std::f64::consts::TAU * 100.0 / 48_000.0;
    let note = (0..300_000).map(|i| (f64::from(i) * step).sin() as f32 * 0.4);
    let note: Vec<f32> = note.collect();
    let (mut p, bundle, parts) = two_parts(dir, &[note])?;
    let (mut player, mut half) = open(&bundle, p.song(), 0)?;
    half.play();
    let mut out = Vec::new();
    let mut effects = Vec::new();
    let kinds = EffectKind::ALL.len();
    for block in 0..150 * kinds + 100 {
        // One in, one moved to the front, and later all out again.
        let edit = match (block / 50, block % 50) {
            (0, _) => false,
            (at, 0) if at <= kinds => {
                effects.push(add(&mut p, parts[0], EffectKind::ALL[at - 1], 700)?);
                true
            }
            (at, 0) if at <= 2 * kinds => {
                let effect = effects[at - kinds - 1];
                let to_index = 0;
                p.apply("Move", &[Op::MoveEffect { effect, to_index }])
                    .map_err(text)?;
                true
            }
            (at, 0) if at <= 3 * kinds => {
                let effect = effects.pop().unwrap_or_default();
                p.apply("Out", &[Op::RemoveEffect { effect }])
                    .map_err(text)?;
                true
            }
            _ => false,
        };
        if edit {
            player.update(p.song()).map_err(text)?;
        }
        player.maintain();
        player.fill();
        let (mut left, mut right) = ([0.0_f32; 128], [0.0_f32; 128]);
        half.process(&mut [&mut left, &mut right], 128);
        out.extend(left);
    }
    ensure(half.underrun_frames() == 0, "it ran dry")?;
    let bends = out[2000..].windows(3);
    let worst = bends.map(|w| (w[0] - 2.0 * w[1] + w[2]).abs());
    let worst = worst.fold(0.0, f32::max);
    ensure(worst < 0.003, &format!("a jump of {worst}"))?;
    Ok(format!(
        "{} edits of a sounding chain, the sharpest bend {worst:.5} of full scale",
        3 * kinds
    ))
}

/// Ones that a song has to do more for than hand them its sound: an amp works
/// late and is blended by the song, and a wave keeps to its beat.
fn check_amp_and_wave(dir: &Path) -> Outcome {
    let audio = [noise(7, FRAMES), noise(8, FRAMES)];
    let (mut p, bundle) = new_song(dir)?;
    let t = take(&mut p, "Take", &audio)?;
    let part = p.song().parts[0].id;
    let clip = add_clip(part, t, Position::in_song(0), FRAMES as u64);
    p.apply("Clip", &[clip]).map_err(text)?;
    add(&mut p, part, EffectKind::Amp, 500)?;
    let tremolo = add(&mut p, part, EffectKind::Tremolo, 1000)?;
    let note = Settings::from([("note".to_string(), "quarter".into())]);
    let set = Op::SetEffect {
        effect: tremolo,
        band: None,
        settings: note,
    };
    p.apply("Note", &[set]).map_err(text)?;
    let bpm = f64::from(p.song().header.tempo_milli_bpm) / 1000.0;
    let song = saved(p)?;
    let (mut player, mut half) = open(&bundle, &song, 0)?;
    let got = render(&mut player, &mut half, 512)?;

    let mut wet = audio.clone();
    let mut amp = Amp::new(RATE, AmpSettings::default());
    let late = amp.latency_frames();
    for side in &mut wet {
        side.extend(vec![0.0; late]);
    }
    let [left, right] = &mut wet;
    amp.process(left, right);
    let mixed = |side: usize| -> Vec<f32> {
        let pairs = audio[side].iter().zip(&wet[side][late..]);
        pairs.map(|(dry, wet)| 0.5 * (dry + wet)).collect()
    };
    let mut want = [mixed(0), mixed(1)];
    let set = ModulationSettings {
        rate: ModRate::Note(NoteLength::Quarter, NoteFeel::Straight),
        ..ModulationSettings::of(ModKind::Tremolo)
    };
    let [left, right] = &mut want;
    Modulation::new(RATE, set, bpm).process(left, right);
    let pairs = got.iter().flatten().zip(want.iter().flatten());
    let away = pairs.map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    let db = 20.0 * f64::from(away).max(1.0e-12).log10();
    ensure(got[0].len() == FRAMES, "another length")?;
    ensure(db < -130.0, &format!("{db:.1} dBFS away"))?;
    Ok(format!(
        "half an amp, {late} frames late, and a tremolo in quarter notes are within \
         {db:.1} dBFS of the processors"
    ))
}

pub fn run_effects_checks() -> Vec<GraphCheck> {
    vec![
        run("song_effects_null", check_null),
        run("song_effects_alignment", check_alignment),
        run("song_effects_are_the_processors", check_processors),
        run("song_effects_amp_and_wave", check_amp_and_wave),
        run("song_effects_block_and_repeat", check_blocks),
        run("song_effects_live_edits", check_live_edits),
    ]
}
