//! What the smart cursor does to recordings.

mod common;

use common::*;
use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_project::model::Clip;
use tonewood_project::{homes_of, Id, Op, Project, Shape, Song, Stretch, Timeline};

/// 10 ms at 48 kHz, and a beat at 120 bpm.
const FADE: u64 = 480;
const BEAT: u64 = 24_000;
const RATE: SampleRate = SampleRate::Hz48000;

struct Studio {
    p: Project,
    part: Id,
    _t: Temp,
}

impl Studio {
    fn new() -> Self {
        let t = Temp::new("cursor");
        let p = Project::create(t.song(), "x").expect("create");
        let part = p.song().parts[1].id;
        Self { p, part, _t: t }
    }

    /// A take of `frames`, played from `start` on.
    fn take(&mut self, name: &str, start: u64, frames: u64) -> (Id, Id) {
        let path = self.p.take_path(name).expect("free name");
        let mut spec = WavSpec::new(RATE, 1, WavBitDepth::Float32);
        spec.time_reference = start;
        write_bwf_wav(&path, &spec, &[&vec![0.1; frames as usize]]).expect("wav");
        let take = (self.p)
            .place_take(&path, self.part, name, "Recorded", 0, WAIT)
            .expect("placed");
        (take, self.p.song().clips.last().expect("clip").id)
    }

    fn shape(&mut self, clips: &[Id], shape: Shape) {
        self.p
            .shape(None, "Shaped", clips, shape, RATE)
            .unwrap_or_else(|e| panic!("{shape:?}: {e}"));
    }

    fn refuses(&mut self, clip: Id, shape: Shape) {
        let before = self.p.song().clone();
        let done = self.p.shape(None, "Shaped", &[clip], shape, RATE);
        assert!(done.is_err(), "{shape:?} was done");
        assert_eq!(*self.p.song(), before);
    }

    fn clip(&self, id: Id) -> &Clip {
        let mut clips = self.p.song().clips.iter();
        clips.find(|c| c.id == id).expect("the clip")
    }

    /// Start and end, first frame of the take, and both fades.
    fn lies(&self, id: Id) -> [u64; 5] {
        let c = self.clip(id);
        let start = start(self.p.song(), c) as u64;
        [
            start,
            start + c.length_frames,
            c.source_offset_frames,
            c.fade_in_frames,
            c.fade_out_frames,
        ]
    }

    /// The take and its frame that sound at `frame`, with the gain of each.
    fn heard(&self, frame: u64) -> Vec<(Id, u64, i32)> {
        let song = self.p.song();
        let clips = song.clips.iter().filter_map(|c| {
            let gone = frame.checked_sub(start(song, c) as u64)?;
            let sounds = gone < c.length_frames;
            sounds.then_some((c.take, c.source_offset_frames + gone, c.gain_centi_db))
        });
        clips.collect()
    }
}

fn start(song: &Song, clip: &Clip) -> i64 {
    let timeline = Timeline::new(song, song.header.active_arrangement, RATE).expect("timeline");
    let tick = timeline.tick_of(&clip.at).expect("in the arrangement");
    timeline.map().sample_of(tick)
}

fn near(a: u64, b: u64) -> bool {
    a.abs_diff(b) <= 30
}

#[test]
fn a_recording_moves_in_musical_time_and_can_be_chosen_where_it_went() {
    let mut s = Studio::new();
    // Late by a little, as played, which stays.
    let (take, clip) = s.take("A", 4 * BEAT + 1_000, 8 * BEAT);
    let was = s.lies(clip);
    s.shape(&[clip], Shape::Move { from: 0, to: BEAT });
    let is = s.lies(clip);
    assert_eq!([is[0], is[1]], [was[0] + BEAT, was[1] + BEAT]);
    assert_eq!(is[2..], was[2..]);
    let homes = homes_of(s.p.song(), take);
    assert_eq!((homes.len(), &homes[0].at), (1, &s.clip(clip).at));

    // Not to before the song, however far it is dragged.
    let far = 40 * BEAT;
    s.shape(&[clip], Shape::Move { from: far, to: 0 });
    assert_eq!(s.lies(clip)[0], 0);
    s.refuses(clip, Shape::Move { from: far, to: 0 });
    s.refuses(clip, Shape::Move { from: 0, to: 3 });
    for _ in 0..2 {
        s.p.undo().expect("undone");
    }
    assert_eq!(s.lies(clip), was);
}

#[test]
fn what_lies_where_a_recording_goes_gives_way_and_what_plays_along_stays() {
    let mut s = Studio::new();
    let (under, long) = s.take("Under", 0, 32 * BEAT);
    let (_, along) = s.take("Along", 40 * BEAT, 8 * BEAT);
    let (over, clip) = s.take("Over", 44 * BEAT, 4 * BEAT);
    let undisturbed = s.lies(along);
    let (from, to) = (44 * BEAT, 8 * BEAT);
    s.shape(&[clip], Shape::Move { from, to });
    assert_eq!(s.lies(along), undisturbed);
    assert_eq!(s.p.song().clips.len(), 4);
    // Alone where it is, but for its crossfades, and the other around it.
    for beat in 0..32 {
        let inside = (8..12).contains(&beat);
        let heard = s.heard(beat * BEAT + BEAT / 2);
        assert_eq!(heard.len(), 1, "beat {beat}");
        assert_eq!(heard[0].0, if inside { over } else { under });
        if !inside {
            assert!(near(heard[0].1, beat * BEAT + BEAT / 2));
        }
    }
    let [start, end, _, fade_in, fade_out] = s.lies(clip);
    assert!(fade_in == FADE && near(fade_out, FADE));
    assert!(near(s.lies(long)[1], start + FADE));
    assert_eq!(s.clip(long).fade_out_frames, FADE);
    assert_eq!(s.heard(end - 1).len(), 2);

    // Two that share a while play along; drawn out, one still does.
    let mut s = Studio::new();
    let (_, a) = s.take("A", 0, 8 * BEAT);
    let (_, b) = s.take("B", 6 * BEAT, 8 * BEAT);
    s.shape(&[a], Shape::End(7 * BEAT));
    let second = s.lies(b);
    s.shape(&[a], Shape::End(8 * BEAT));
    assert_eq!(s.lies(b), second);
}

#[test]
fn edges_trim_to_the_beat_and_come_back_as_far_as_was_recorded() {
    let mut s = Studio::new();
    let (_, clip) = s.take("A", 4 * BEAT, 8 * BEAT);
    let whole = s.lies(clip);
    s.shape(&[clip], Shape::Start(6 * BEAT));
    let [start, end, offset, fade_in, _] = s.lies(clip);
    // All there on the beat.
    assert!(near(start + fade_in, 6 * BEAT) && start + fade_in <= 6 * BEAT);
    assert!(near(fade_in, FADE) && fade_in >= FADE);
    assert_eq!((offset, end), (start - 4 * BEAT, whole[1]));
    s.shape(&[clip], Shape::End(10 * BEAT));
    assert_eq!(s.lies(clip)[1], 10 * BEAT);
    assert_eq!(s.lies(clip)[4], FADE);
    s.refuses(clip, Shape::Start(10 * BEAT));
    s.refuses(clip, Shape::End(6 * BEAT));
    s.shape(&[clip], Shape::Start(0));
    s.shape(&[clip], Shape::End(100 * BEAT));
    assert_eq!(s.lies(clip)[..3], whole[..3]);

    // Drawn out over another, that gives way.
    let (_, next) = s.take("B", 14 * BEAT, 4 * BEAT);
    s.shape(&[clip], Shape::End(10 * BEAT));
    s.shape(
        &[next],
        Shape::Move {
            from: 14 * BEAT,
            to: 10 * BEAT,
        },
    );
    s.shape(&[clip], Shape::End(11 * BEAT));
    let ([_, end, ..], [start, _, _, fade_in, _]) = (s.lies(clip), s.lies(next));
    assert!(near(end, start + FADE) && fade_in == FADE);
}

#[test]
fn a_split_is_not_heard_until_the_pieces_part_and_not_once_they_meet_again() {
    let mut s = Studio::new();
    let (take, a) = s.take("A", 4 * BEAT, 8 * BEAT);
    let before = s.lies(a);
    s.shape(&[a], Shape::Split(8 * BEAT + 7));
    let b = s.p.song().clips.last().expect("two").id;
    assert_ne!(a, b);
    let split = [s.lies(a), s.lies(b)];
    assert_eq!(split[0], [before[0], 8 * BEAT, before[2], 0, 0]);
    assert_eq!(split[1], [8 * BEAT, before[1], 4 * BEAT, 0, 0]);
    s.refuses(a, Shape::Split(8 * BEAT));
    s.refuses(a, Shape::Split(20 * BEAT));

    let (from, to) = (8 * BEAT, 10 * BEAT);
    s.shape(&[b], Shape::Move { from, to });
    let [start, .., fade_in, _] = s.lies(b);
    assert!(near(start + fade_in, 10 * BEAT), "{:?}", s.lies(b));
    assert_eq!(s.clip(a).fade_out_frames, FADE);
    // It was played where most of it still is.
    assert_eq!(homes_of(s.p.song(), take).len(), 1);
    assert_eq!(homes_of(s.p.song(), take)[0].at, s.clip(a).at);
    s.shape(&[b], Shape::Move { from: to, to: from });
    let healed = [s.lies(a), s.lies(b)];
    assert_eq!(healed[0][3..], [0, 0]);
    assert_eq!(healed[1][3..], [0, 0]);
    assert_eq!(healed[0][1], healed[1][0]);
    for frame in (before[0]..before[1]).step_by(997) {
        assert_eq!(s.heard(frame), [(take, frame - 4 * BEAT, 0)]);
    }

    // At another level they crossfade; at the same they are one again.
    s.shape(&[b], Shape::Gain(-600));
    assert!(s.clip(b).fade_in_frames >= FADE);
    assert_eq!(s.clip(a).fade_out_frames, FADE);
    s.shape(&[a], Shape::Gain(-600));
    assert_eq!(
        (s.clip(a).fade_out_frames, s.clip(b).fade_in_frames),
        (0, 0)
    );

    // One gone, the other fades, and its take can still be chosen.
    s.shape(&[a], Shape::Remove);
    assert!(s.clip(b).fade_in_frames >= FADE);
    let stretch = Stretch {
        from: 0,
        to: 16 * BEAT,
    };
    s.p.choose_take("Chose", take, stretch).expect("there");
    assert_eq!(s.lies(s.p.song().clips[0].id)[..2], before[..2]);
}

#[test]
fn two_mics_are_shaped_as_one() {
    let mut s = Studio::new();
    let (_, a) = s.take("Neck", 4 * BEAT, 8 * BEAT);
    let (_, b) = s.take("Body", 4 * BEAT, 8 * BEAT);
    let gain = Op::SetClipGain {
        clip: b,
        centi_db: -300,
    };
    s.p.apply("Softer", &[gain]).expect("ok");
    s.shape(&[a, b], Shape::Gain(200));
    assert_eq!([a, b].map(|c| s.clip(c).gain_centi_db), [200, -100]);
    for shape in [
        Shape::Move {
            from: 0,
            to: 3 * BEAT,
        },
        Shape::Start(8 * BEAT),
        Shape::End(14 * BEAT),
        Shape::FadeIn(5_000),
        Shape::FadeOut(BEAT),
    ] {
        s.shape(&[a, b], shape);
        assert_eq!(s.lies(a), s.lies(b), "{shape:?}");
    }
    assert_eq!(s.lies(a)[3..], [5_000, BEAT]);
    // An edge inside the recording never clicks.
    s.shape(&[a, b], Shape::FadeIn(0));
    s.shape(&[a, b], Shape::Split(10 * BEAT));
    assert_eq!(s.lies(a)[3], FADE);
    assert_eq!(s.p.song().clips.len(), 4);
}

/// Any order of edits keeps a song that is valid, and undo takes each back.
#[test]
fn any_order_of_edits_holds_together() {
    let mut done = 0;
    for seed in 1..=60_u64 {
        let mut s = Studio::new();
        s.p.apply(
            "Tempo",
            &[Op::SetTempo {
                milli_bpm: 97_300 + 1_000 * seed as u32,
            }],
        )
        .expect("ok");
        let mut takes = Vec::new();
        for n in 0..3 {
            takes.push(
                s.take(&format!("T{n}"), n * 5 * BEAT + 77 * seed, 8 * BEAT)
                    .0,
            );
        }
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut random = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        for _ in 0..40 {
            let clips = &s.p.song().clips;
            if clips.is_empty() {
                break;
            }
            let clip = clips[random(clips.len() as u64) as usize].id;
            let at = random(24) * BEAT;
            let shape = match random(16) {
                0..=4 => Shape::Move {
                    from: random(24) * BEAT,
                    to: at,
                },
                5..=6 => Shape::Start(at),
                7..=8 => Shape::End(at),
                9 => Shape::FadeIn(random(BEAT)),
                10 => Shape::FadeOut(random(BEAT)),
                11 => Shape::Gain(random(1_000) as i32 - 500),
                12..=14 => Shape::Split(at),
                _ => Shape::Remove,
            };
            let before = s.p.song().clone();
            if s.p.shape(None, "Shaped", &[clip], shape, RATE).is_ok() {
                done += 1;
                let after = s.p.song().clone();
                for c in &after.clips {
                    let take = after
                        .takes
                        .iter()
                        .find(|t| t.id == c.take)
                        .expect("its take");
                    let inside = (
                        // Up to a tick of its start is left out anyway.
                        c.source_offset_frames > 60,
                        c.source_offset_frames + c.length_frames < take.frames,
                    );
                    let goes_on = |edge: i64, first: bool| {
                        after.clips.iter().any(|o| {
                            let other =
                                start(&after, o) + if first { o.length_frames as i64 } else { 0 };
                            o.id != c.id && o.take == c.take && (other - edge).abs() <= 2
                        })
                    };
                    let from = start(&after, c);
                    assert!(from >= 0, "seed {seed} {shape:?}");
                    assert!(
                        !inside.0 || c.fade_in_frames > 0 || goes_on(from, true),
                        "seed {seed} {shape:?}: {c:?} clicks at its start"
                    );
                    assert!(
                        !inside.1
                            || c.fade_out_frames > 0
                            || goes_on(from + c.length_frames as i64, false),
                        "seed {seed} {shape:?}: {c:?} clicks at its end"
                    );
                }
                // What changes nothing is not a step to undo.
                if after == before {
                    continue;
                }
                s.p.undo().expect("undone");
                assert_eq!(*s.p.song(), before);
                s.p.redo().expect("done again");
                assert_eq!(*s.p.song(), after);
            }
        }
    }
    assert!(done > 500, "only {done} edits were done");
}
