//! Mix settings that change over the song. A constant take of 1 makes the
//! render the gain itself, which is compared with the rule of Spec Section 8.1
//! worked out here one frame at a time from the song's musical positions.

mod common;

use common::*;
use tonewood_dsp::{ClearBand, SampleRate, StudioRoom};
use tonewood_playback::{PlayerConfig, FADE_MS, SECTION_RAMP_MS};
use tonewood_project::model::{
    Adjustment, Curve, CurvePoint, Extra, FadeOut, MixSnapshot, SnapshotAssignment, SnapshotValue,
    Target, TempoPoint,
};
use tonewood_project::{Id, Song, Timeline, PPQ};

/// Frames in a section's ramp and in a switch's, at 48 kHz.
const RAMP: i64 = 2400;
const SWITCH: i64 = 480;

fn adjust(rig: &mut Rig, section: Id, owner: Id, control: &str, value: i64) {
    let id = rig.id();
    let arrangement = rig.song.header.active_arrangement;
    rig.song.adjustments.push(Adjustment {
        id,
        arrangement,
        section,
        target: Target::new(Some(owner), control),
        value,
        extra: Extra::new(),
    });
}

fn curve(rig: &mut Rig, section: Option<Id>, owner: Id, control: &str, points: &[(i64, i64)]) {
    let id = rig.id();
    let arrangement = rig.song.header.active_arrangement;
    let points = points.iter().map(|&(tick, value)| CurvePoint {
        tick,
        value,
        extra: Extra::new(),
    });
    rig.song.curves.push(Curve {
        id,
        arrangement,
        section,
        target: Target::new(Some(owner), control),
        points: points.collect(),
        extra: Extra::new(),
    });
}

fn snapshot(rig: &mut Rig, sections: &[Id], values: &[(Id, &str, i64)]) {
    let snapshot = rig.id();
    let values = values.iter().map(|&(owner, control, value)| SnapshotValue {
        target: Target::new(Some(owner), control),
        value,
        extra: Extra::new(),
    });
    rig.song.mix_snapshots.push(MixSnapshot {
        id: snapshot,
        name: format!("Mix {snapshot}"),
        values: values.collect(),
        extra: Extra::new(),
    });
    for &section in sections {
        let id = rig.id();
        let arrangement = rig.song.header.active_arrangement;
        rig.song.snapshot_assignments.push(SnapshotAssignment {
            id,
            arrangement,
            section,
            snapshot,
            extra: Extra::new(),
        });
    }
}

fn fade_out(rig: &mut Rig, start: i64, end: i64, shape: &str) {
    rig.song.arrangements[0].fade_out = Some(FadeOut {
        start_ticks_before_end: start,
        end_ticks_before_end: end,
        shape: shape.into(),
        extra: Extra::new(),
    });
}

/// A take of 1 on part `part` from the song's start.
fn steady(rig: &mut Rig, part: usize, lane: Option<Id>, frames: i64) {
    let take = rig.take(&[vec![1.0; frames as usize]]);
    rig.clip(part, lane, take, 0);
}

fn db(centi_db: f64) -> f64 {
    if centi_db <= -12_000.0 {
        0.0
    } else {
        10.0_f64.powf(centi_db / 2000.0)
    }
}

fn smooth(x: f64) -> f64 {
    x * x * (3.0 - 2.0 * x)
}

/// The rule for one control, for a song at a steady 25 frames per tick whose
/// curves do not jump.
struct Rule<'a> {
    song: &'a Song,
    owner: Id,
    control: &'a str,
    base: f64,
    low: f64,
    high: f64,
}

impl Rule<'_> {
    fn ours(&self, t: &Target) -> bool {
        t.owner == Some(self.owner) && t.control == self.control
    }

    fn drawn(&self, section: Option<Id>, tick: f64) -> Option<f64> {
        let mut curves = self.song.curves.iter();
        let points = &curves
            .find(|c| c.section == section && self.ours(&c.target))?
            .points;
        let after = points.iter().position(|p| p.tick as f64 > tick);
        Some(match after {
            Some(0) => points[0].value as f64,
            None => points.last()?.value as f64,
            Some(i) => {
                let (a, b) = (&points[i - 1], &points[i]);
                let x = (tick - a.tick as f64) / (b.tick - a.tick) as f64;
                a.value as f64 * (1.0 - x) + b.value as f64 * x
            }
        })
    }

    /// The value section `index` asks for at `frame`, inside it or not.
    fn asked(&self, index: usize, starts: &[(Id, i64)], frame: i64) -> f64 {
        let (section, start) = starts[index];
        let tick = frame as f64 / TICK as f64;
        let curve = self
            .drawn(Some(section), tick - start as f64)
            .or_else(|| self.drawn(None, tick));
        let stored = || {
            let mut assigned = self.song.snapshot_assignments.iter();
            let snapshot = assigned.find(|a| a.section == section)?.snapshot;
            let mut snapshots = self.song.mix_snapshots.iter();
            let values = &snapshots.find(|s| s.id == snapshot)?.values;
            let value = values.iter().find(|v| self.ours(&v.target))?;
            Some(value.value as f64)
        };
        let value = curve.or_else(stored).unwrap_or(self.base);
        let mut adjustments = self.song.adjustments.iter();
        let adjustment = adjustments.find(|a| a.section == section && self.ours(&a.target));
        (value + adjustment.map_or(0.0, |a| a.value as f64)).clamp(self.low, self.high)
    }

    fn at(&self, starts: &[(Id, i64)], frame: i64) -> f64 {
        let next = starts.iter().skip(1).position(|s| s.1 * TICK > frame);
        let Some(index) = next else {
            return self.asked(starts.len() - 1, starts, frame);
        };
        let now = self.asked(index, starts, frame);
        let downbeat = starts[index + 1].1 * TICK;
        let changes =
            self.asked(index, starts, downbeat) != self.asked(index + 1, starts, downbeat);
        if !changes || frame < downbeat - RAMP {
            return now;
        }
        let x = (frame - (downbeat - RAMP)) as f64 / RAMP as f64;
        now + (self.asked(index + 1, starts, frame) - now) * smooth(x)
    }
}

fn starts(song: &Song) -> Vec<(Id, i64)> {
    let mut at = 0;
    let order = song.arrangements[0].order.iter();
    order
        .map(|&id| {
            let start = at;
            at += song.section(id).unwrap().length_ticks;
            (id, start)
        })
        .collect()
}

fn close(got: f32, want: f64, what: &dyn Fn() -> String) {
    assert!(
        (f64::from(got) - want).abs() < 2e-6,
        "{}: {got} {want}",
        what()
    );
}

/// Checks a render of part 0, all of it one lane, against the rule.
fn check(rig: &Rig, lane: Id, got: &[Vec<f32>; 2], what: &str) {
    let song = &rig.song;
    let part = &song.parts[0];
    let rule = |owner, control, base: i32, low: f64, high: f64| Rule {
        song,
        owner,
        control,
        base: base.into(),
        low,
        high,
    };
    let level = rule(part.id, "level", part.level_centi_db, -12_000.0, 1200.0);
    let pan = rule(part.id, "pan", part.pan, -1000.0, 1000.0);
    let blend = rule(lane, "blend", part.lanes[0].blend, 0.0, 1000.0);
    let starts = starts(song);
    for frame in 0..got[0].len() {
        let at = frame as i64;
        let gain = db(level.at(&starts, at)) * blend.at(&starts, at) / 500.0;
        let p = pan.at(&starts, at) / 1000.0;
        let says = || format!("{what}, frame {frame}");
        close(got[0][frame], gain * (1.0 - p).sqrt(), &says);
        close(got[1][frame], gain * (1.0 + p).sqrt(), &says);
    }
}

/// Five sections with snapshots, curves in sections and across the song, and
/// adjustments, some out of range.
fn random_song(random: &mut Random) -> (Rig, Id) {
    let mut rig = Rig::new("automation");
    let lane = rig.lane(0, 400);
    let part = rig.part(0);
    rig.song.parts[0].level_centi_db = -300;
    rig.song.parts[0].pan = 100;
    let sections: Vec<Id> = (0..5)
        .map(|_| rig.section(random.range(200, 1200)))
        .collect();
    let length: i64 = rig.song.sections.iter().map(|s| s.length_ticks).sum();
    steady(&mut rig, 0, Some(lane), length * TICK);
    let controls = [
        (part, "level", -3000, 1500),
        (part, "pan", -1300, 1300),
        (lane, "blend", -200, 1300),
    ];
    for (owner, control, low, high) in controls {
        if random.range(0, 1) == 0 {
            let points = [
                (random.range(0, 900), random.range(low, high)),
                (random.range(1000, 2000), random.range(low, high)),
                (random.range(2100, 4000), random.range(low, high)),
            ];
            curve(&mut rig, None, owner, control, &points);
        }
        for &section in &sections {
            if random.range(0, 2) == 0 {
                let points = [
                    (random.range(-300, 0), random.range(low, high)),
                    (random.range(1, 300), random.range(low, high)),
                    (random.range(301, 900), random.range(low, high)),
                ];
                curve(&mut rig, Some(section), owner, control, &points);
            }
            if random.range(0, 1) == 0 {
                let value = random.range(low / 4, high / 4);
                adjust(&mut rig, section, owner, control, value);
            }
        }
    }
    let chosen = [sections[random.range(0, 4) as usize]];
    snapshot(
        &mut rig,
        &chosen,
        &[(part, "level", -900), (lane, "blend", 700)],
    );
    (rig, lane)
}

#[test]
fn the_ramps_are_the_documented_lengths() {
    assert_eq!((SECTION_RAMP_MS * 48.0) as i64, RAMP);
    assert_eq!((FADE_MS * 48.0) as i64, SWITCH);
}

#[test]
fn every_frame_is_as_the_rule_says_at_any_block_size_and_from_anywhere() {
    for seed in 0..12 {
        let mut random = Random::new(seed);
        let (rig, lane) = random_song(&mut random);
        let whole = rig.render(config(), 512);
        check(&rig, lane, &whole, &format!("seed {seed}"));
        for (block, worker_threads) in [(1, 0), (77, 2), (5000, 0)] {
            let config = PlayerConfig {
                worker_threads,
                ..config()
            };
            assert_same(&rig.render(config, block), &whole, "block size");
        }

        // From the middle of whatever is moving there, rendered and played.
        let (mut player, mut audio) = rig.open(config());
        let end = player.extent().1;
        for _ in 0..6 {
            let from = random.range(0, end - 3000);
            let slice = |from: i64, to: i64| {
                [0, 1].map(|s: usize| whole[s][from as usize..to as usize].to_vec())
            };
            let got = render(&mut player, &mut audio, from, from + 3000, 333);
            assert_same(&got, &slice(from, from + 3000), "rendered from the middle");

            audio.locate(from);
            step(&mut player, &mut audio, 64);
            fade_in(&mut player, &mut audio);
            let from = from + FADE as i64;
            let got = step(&mut player, &mut audio, 2000);
            assert_same(&got, &slice(from, from + 2000), "played from the middle");
            audio.stop();
            step(&mut player, &mut audio, 1000);
        }
    }
}

#[test]
fn a_section_change_is_over_on_the_downbeat_and_does_not_click() {
    let mut rig = Rig::new("downbeat");
    let part = rig.part(0);
    rig.section(1000);
    let quiet = rig.section(1000);
    rig.section(1000);
    steady(&mut rig, 0, None, 3000 * TICK);
    adjust(&mut rig, quiet, part, "level", -12_000);
    let [out, _] = rig.render(config(), 512);
    let (down, up) = (1000 * TICK as usize, 2000 * TICK as usize);
    let ramp = RAMP as usize;
    assert!(out[..=down - ramp].iter().all(|&x| x == 1.0));
    assert!(out[down - ramp + 10] < 1.0);
    assert!(out[down..=up - ramp].iter().all(|&x| x == 0.0));
    assert!(out[up - 1] < 1.0 && out[up - 1] > 0.99);
    assert!(out[up..].iter().all(|&x| x == 1.0));
    // No steeper than the fades of play and stop.
    let steepest = out
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max);
    println!("steepest step {steepest}");
    assert!(steepest < 1.5 / FADE as f32);
}

#[test]
fn a_section_takes_its_mix_along_when_it_is_moved_and_when_the_tempo_changes() {
    let mut random = Random::new(40);
    let (mut rig, lane) = random_song(&mut random);
    let before = rig.render(config(), 512);
    rig.song.arrangements[0].order.rotate_left(2);
    rig.song.arrangements[0].order.swap(0, 1);
    let after = rig.render(config(), 512);
    assert!(before[0] != after[0]);
    check(&rig, lane, &after, "reordered");

    // Half the tempo: the same settings at twice the frame, away from ramps.
    let mut rig = Rig::new("tempo");
    let part = rig.part(0);
    rig.section(1000);
    let second = rig.section(1000);
    steady(&mut rig, 0, None, 4000 * TICK);
    curve(&mut rig, None, part, "level", &[(100, 0), (900, -2000)]);
    adjust(&mut rig, second, part, "level", -600);
    let fast = rig.render(config(), 512);
    rig.song.header.tempo_milli_bpm = 60_000;
    let slow = rig.render(config(), 512);
    let ramp = 2 * RAMP as usize;
    for frame in (0..25_000 - ramp).chain(25_000..50_000) {
        let says = || format!("frame {frame}");
        close(slow[0][2 * frame], fast[0][frame].into(), &says);
    }
    assert_eq!(slow[0][50_000], db(-2600.0) as f32);
}

#[test]
fn a_curve_follows_a_bending_tempo() {
    let mut rig = Rig::new("bend");
    let part = rig.part(0);
    let section = rig.section(8 * PPQ);
    rig.song.sections[0].tempo = vec![
        TempoPoint::new(PPQ, 60_000, Some(-600)),
        TempoPoint::new(5 * PPQ, 240_000, None),
        TempoPoint::new(6 * PPQ, 90_000, None),
    ];
    let points = [(0, 0), (8 * PPQ, -4800)];
    curve(&mut rig, Some(section), part, "level", &points);
    let timeline =
        Timeline::new(&rig.song, rig.song.arrangements[0].id, SampleRate::Hz48000).unwrap();
    let map = timeline.map();
    let end = map.sample_of(8 * PPQ);
    steady(&mut rig, 0, None, end);
    let [out, _] = rig.render(config(), 512);
    let mut off = 0.0_f64;
    for tick in 0..8 * PPQ {
        // A tick is on the grid the curve is drawn on, so nothing is rounded
        // but its frame.
        let want = -4800.0 * tick as f64 / (8 * PPQ) as f64;
        let frame = map.sample_of(tick);
        let got = 2000.0 * f64::from(out[frame as usize]).log10();
        // Two frames of the steepest stretch are 0.0025 hundredths of a dB
        // times two at 240 BPM.
        assert!((got - want).abs() < 0.12, "tick {tick}: {got} {want}");
        off = off.max((got + 4800.0 * frame as f64 / end as f64).abs());
    }
    assert!(off > 300.0, "the tempo makes no difference: {off}");
    let steps = out.windows(2).map(|w| (w[1] - w[0]).abs());
    assert!(steps.fold(0.0, f32::max) < 1e-4, "a staircase");
}

#[test]
fn a_jump_in_a_curve_is_a_ramp_that_ends_on_its_tick() {
    let mut rig = Rig::new("jump");
    let part = rig.part(0);
    let section = rig.section(3000);
    steady(&mut rig, 0, None, 3000 * TICK);
    // The one in the middle is never heard.
    let points = [
        (500, -300),
        (1000, -300),
        (1000, 900),
        (1000, -900),
        (2000, 0),
    ];
    curve(&mut rig, Some(section), part, "level", &points);
    let [out, _] = rig.render(config(), 512);
    let jump = 1000 * TICK;
    for (frame, &got) in out.iter().enumerate() {
        let at = frame as i64;
        let value = if at < jump {
            let x = (at - (jump - RAMP)).max(0) as f64 / RAMP as f64;
            -300.0 - 600.0 * smooth(x)
        } else {
            (-900.0 + 900.0 * (at - jump) as f64 / jump as f64).min(0.0)
        };
        close(got, db(value), &|| format!("frame {frame}"));
    }
}

#[test]
fn mute_is_a_switch_that_an_adjustment_sets() {
    let mut rig = Rig::new("mute");
    let (vocals, drums) = (rig.part(0), rig.part(5));
    let first = rig.section(1000);
    let second = rig.section(1000);
    rig.section(1000);
    for part in [0, 5] {
        steady(&mut rig, part, None, 3000 * TICK);
    }
    rig.song.parts[5].mute = true;
    // Muted from half way through the first section, but for the second.
    curve(&mut rig, None, vocals, "mute", &[(0, 0), (500, 1)]);
    adjust(&mut rig, second, vocals, "mute", 0);
    adjust(&mut rig, first, drums, "mute", 0);
    let [out, _] = rig.render(config(), 512);
    let want = |frame: i64| {
        let way =
            |to: i64| smooth(((frame - (to - SWITCH)) as f64 / SWITCH as f64).clamp(0.0, 1.0));
        let vocals = 1.0 - way(500 * TICK) + way(1000 * TICK) - way(2000 * TICK);
        vocals + 1.0 - way(1000 * TICK)
    };
    for (frame, &got) in out.iter().enumerate() {
        close(got, want(frame as i64), &|| format!("frame {frame}"));
    }
    assert!(out[2000 * TICK as usize..].iter().all(|&x| x == 0.0));

    // Another part's solo still wins.
    rig.song.parts[1].solo = true;
    let [out, _] = rig.render(config(), 512);
    assert!(out.iter().all(|&x| x == 0.0));
}

/// Two parts with everything in use: noise, a lane, the room, making room.
fn full(random: &mut Random) -> (Rig, [Id; 3]) {
    let mut rig = Rig::new("full");
    let lane = rig.lane(1, 300);
    let takes: Vec<Id> = (0..2)
        .map(|_| {
            let sides = [0, 1].map(|_| noise(random, 60_000, 0.4));
            rig.take(&sides)
        })
        .collect();
    rig.clip(0, None, takes[0], 0);
    rig.clip(1, Some(lane), takes[1], 40);
    rig.song.parts[1].distance = 300;
    rig.song.header.studio_room = Some(StudioRoom::Booth.name().into());
    let vocals = rig.part(0);
    rig.make_room(1, vocals, ClearBand::Vocal, 600);
    let ids = [vocals, rig.part(1), lane];
    (rig, ids)
}

#[test]
fn one_section_with_a_setting_is_the_song_with_that_setting() {
    let mut random = Random::new(3);
    let (mut rig, [vocals, guitar, lane]) = full(&mut random);
    let section = rig.section(2400);
    let plain = rig.render(config(), 512);
    // What changes nothing leaves every bit alone.
    adjust(&mut rig, section, vocals, "level", 0);
    snapshot(&mut rig, &[section], &[(guitar, "distance", 300)]);
    assert_same(&rig.render(config(), 512), &plain, "no change");

    rig.song.mix_snapshots[0].values[0].value = 100;
    adjust(&mut rig, section, vocals, "level", -432);
    rig.song.adjustments.remove(0);
    adjust(&mut rig, section, guitar, "distance", 550);
    adjust(&mut rig, section, vocals, "distance", 200);
    adjust(&mut rig, section, guitar, "pan", -333);
    curve(&mut rig, Some(section), lane, "blend", &[(700, 810)]);
    let automated = rig.render(config(), 512);

    rig.song.mix_snapshots.clear();
    rig.song.snapshot_assignments.clear();
    rig.song.adjustments.clear();
    rig.song.curves.clear();
    rig.song.parts[0].level_centi_db = -432;
    rig.song.parts[0].distance = 200;
    rig.song.parts[1].distance = 650;
    rig.song.parts[1].pan = -333;
    rig.song.parts[1].lanes[0].blend = 810;
    // Also as long: the room is waited for either way.
    assert_same(&automated, &rig.render(config(), 512), "set or automated");
    assert!(automated[0].len() > 62_000);
}

#[test]
fn no_room_is_made_for_what_the_song_silences() {
    for control in ["mute", "level"] {
        let mut random = Random::new(4);
        let (mut rig, [vocals, _, _]) = full(&mut random);
        let sections = [rig.section(600), rig.section(1800)];
        let silence = if control == "mute" { 1 } else { -12_000 };
        for section in sections {
            adjust(&mut rig, section, vocals, control, silence);
        }
        let silenced = rig.render(config(), 512);
        rig.song.adjustments.remove(1);
        let at_first = rig.render(config(), 512);
        let made = std::mem::take(&mut rig.song.parts[1].make_room);
        let none = rig.render(config(), 512);
        rig.song.adjustments.clear();
        rig.song.parts[0].mute = true;
        assert_same(&silenced, &rig.render(config(), 512), "silent throughout");
        rig.song.parts[1].make_room = made;

        // Heard again from the second section on.
        let back = 600 * TICK as usize - RAMP as usize;
        assert_eq!(at_first[0][..back], none[0][..back], "{control}");
        assert!(at_first[0][back + 9_000..] != none[0][back + 9_000..]);
    }
}

#[test]
fn an_edit_while_playing_glides_and_ends_exactly_on_the_new_song() {
    let mut random = Random::new(8);
    let (mut rig, _) = random_song(&mut random);
    rig.song.curves.clear();
    let part = rig.part(0);
    let order = rig.song.arrangements[0].order.clone();
    let edits: [&dyn Fn(&mut Rig); 6] = [
        &|rig| adjust(rig, order[1], part, "pan", 900),
        &|rig| curve(rig, None, part, "level", &[(0, 0), (4000, -2400)]),
        &|rig| rig.song.arrangements[0].order.reverse(),
        &|rig| rig.song.parts[0].level_centi_db = -1200,
        &|rig| fade_out(rig, 3000, 0, "linear"),
        &|rig| {
            // Back to a song without any.
            rig.song.curves.clear();
            rig.song.adjustments.clear();
            rig.song.snapshot_assignments.clear();
            rig.song.arrangements[0].fade_out = None;
        },
    ];
    for mix_only in [false, true] {
        let saved = rig.song.clone();
        let (mut player, mut audio) = rig.open(config());
        audio.play();
        step(&mut player, &mut audio, 2000);
        let mut last = step(&mut player, &mut audio, 64)[0][63];
        for (i, edit) in edits.iter().enumerate() {
            edit(&mut rig);
            // The clip counts from the song's start, so only the mix changes.
            if mix_only {
                player.update_mix(&rig.song);
            } else {
                player.update(&rig.song).unwrap();
            }
            let at = audio.position() as usize;
            let mut got = [Vec::new(), Vec::new()];
            for frames in [1, 63, 500, 1500, 1500, 1500] {
                let block = step(&mut player, &mut audio, frames);
                for (got, block) in got.iter_mut().zip(block) {
                    got.extend(block);
                }
            }
            let whole = rig.render(config(), 512);
            let settled = 4500;
            let after = got.clone().map(|side| side[settled..].to_vec());
            let want = whole.map(|side| side[at + settled..at + got[0].len()].to_vec());
            assert_same(&after, &want, &format!("edit {i}"));
            let mut steepest = (got[0][0] - last).abs();
            for w in got[0].windows(2) {
                steepest = steepest.max((w[1] - w[0]).abs());
            }
            assert!(steepest < 0.012, "edit {i}: a step of {steepest}");
            last = *got[0].last().unwrap();
        }
        rig.song = saved;
    }
}

#[test]
fn a_clip_added_while_playing_starts_where_its_curves_are() {
    let mut rig = Rig::new("added");
    let part = rig.part(0);
    let lane = rig.lane(0, 500);
    steady(&mut rig, 3, None, 2000 * TICK);
    curve(&mut rig, None, part, "level", &[(0, -2000), (2000, -600)]);
    curve(&mut rig, None, lane, "blend", &[(0, 100), (2000, 900)]);
    let (mut player, mut audio) = rig.open(config());
    fade_in(&mut player, &mut audio);
    steady(&mut rig, 0, Some(lane), 2000 * TICK);
    player.update(&rig.song).unwrap();
    let got = step(&mut player, &mut audio, 1000);
    let whole = rig.render(config(), 512);
    let want = whole.map(|side| side[FADE..FADE + 1000].to_vec());
    assert_same(&got, &want, "from its first frame");
}

#[test]
fn the_fade_out_takes_everything_to_silence() {
    for (shape, gain) in [
        ("linear", (|x| 1.0 - x) as fn(f64) -> f64),
        ("exponential", |x| {
            (10.0_f64.powf(-60.0 * x / 20.0) - 0.001) / 0.999
        }),
        ("from a later version", |x| 1.0 - x),
    ] {
        let mut random = Random::new(5);
        let (mut rig, _) = full(&mut random);
        // The clips end at 2.4 thousand ticks; the room rings on after them.
        rig.section(3000);
        let whole = rig.render(config(), 512);
        fade_out(&mut rig, 1500, 400, shape);
        let (mut player, mut audio) = rig.open(config());
        let (start, end) = (1500 * TICK, 2600 * TICK);
        assert_eq!(player.extent(), (0, end), "nothing is rendered after it");
        assert_eq!(player.song_fade().unwrap().end(), end);
        assert_eq!(player.notes().len(), usize::from(shape.contains(' ')));
        let faded = render(&mut player, &mut audio, 0, end + 5000, 512);
        for side in 0..2 {
            assert!(whole[side][end as usize - 10..].iter().any(|&x| x != 0.0));
            for (frame, &x) in faded[side].iter().enumerate() {
                let at = (frame as i64 - start) as f64 / (end - start) as f64;
                let want = f64::from(whole[side][frame]) * gain(at.clamp(0.0, 1.0));
                close(x, want, &|| format!("{shape}, frame {frame}"));
                if frame as i64 <= start {
                    assert_eq!(x, whole[side][frame], "before the fade");
                }
                if frame as i64 >= end {
                    assert_eq!(x.to_bits(), 0, "not complete silence");
                }
            }
        }
        for block in [1, 700] {
            let got = render(&mut player, &mut audio, 0, end + 5000, block);
            assert_same(&got, &faded, "block size");
        }
        // Left to the caller.
        let (mut player, mut audio) = rig.open(PlayerConfig {
            song_fade: false,
            ..config()
        });
        assert_eq!(player.extent(), (0, end));
        assert!(player.song_fade().is_some());
        let got = render(&mut player, &mut audio, 0, end, 512);
        let cut = [0, 1].map(|s: usize| whole[s][..end as usize].to_vec());
        assert_same(&got, &cut, "unfaded");
    }
}

#[test]
fn a_fade_of_no_length_does_not_click_and_one_without_sections_waits_for_some() {
    let mut rig = Rig::new("cut");
    steady(&mut rig, 0, None, 1000 * TICK);
    fade_out(&mut rig, 200, 200, "linear");
    let (player, _audio) = rig.open(config());
    assert_eq!(player.extent(), (0, 1000 * TICK));
    assert!(
        player.notes()[0].contains("no sections"),
        "{:?}",
        player.notes()
    );
    rig.section(1000);
    let [out, _] = rig.render(config(), 512);
    assert_eq!(out.len() as i64, 800 * TICK);
    assert_eq!(out[out.len() - FADE], 1.0);
    let step = |w: &[f32]| (w[1] - w[0]).abs();
    assert!(out.windows(2).map(step).fold(0.0, f32::max) < 1.1 / FADE as f32);
    assert!(out[out.len() - 1] < 1.1 / FADE as f32);
}
