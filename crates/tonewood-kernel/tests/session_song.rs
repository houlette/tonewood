//! A song in the session: who moves the transport, and what the click, the
//! clock and a take make of it.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use common::{config, settings, temp_path, Rig};
use tonewood_dsp::{
    read_bwf_wav, ClickConfig, MapClick, MeterChange, SampleRate, SectionCues, TempoChange,
    TempoMap, WavBitDepth, WavSpec,
};
use tonewood_kernel::session::{RecordError, SongAudio};

/// Plays its position as sound, once `ready`, and 100 frames of 0.5 past a
/// stop or locate.
struct Script {
    ready: Arc<AtomicBool>,
    dropped: Arc<AtomicBool>,
    playing: bool,
    sounding: bool,
    tail: usize,
    position: u64,
    /// Goes back to its start from this frame.
    until: Option<u64>,
}

const TAIL: usize = 100;

fn sound(frame: u64) -> f32 {
    (frame % 4_096) as f32 / 16_384.0
}

impl Script {
    fn new(ready: bool) -> (Box<Self>, Arc<AtomicBool>, Arc<AtomicBool>) {
        let ready = Arc::new(AtomicBool::new(ready));
        let dropped = Arc::new(AtomicBool::new(false));
        let song = Self {
            ready: Arc::clone(&ready),
            dropped: Arc::clone(&dropped),
            playing: false,
            sounding: false,
            tail: 0,
            position: 0,
            until: None,
        };
        (Box::new(song), ready, dropped)
    }

    fn fade(&mut self) {
        if std::mem::take(&mut self.sounding) {
            self.tail = TAIL;
        }
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::Relaxed);
    }
}

impl SongAudio for Script {
    fn play(&mut self) {
        self.playing = true;
    }
    fn stop(&mut self) {
        self.playing = false;
        self.fade();
    }
    fn locate(&mut self, frame: u64) {
        self.fade();
        self.position = frame;
    }
    fn position(&self) -> u64 {
        self.position
    }
    fn place(&self, position: u64) -> (u64, u64) {
        match self.until {
            None => (position, u64::MAX),
            Some(end) => (position % end, end - position % end),
        }
    }
    fn is_silent(&self) -> bool {
        !self.sounding && self.tail == 0
    }
    fn process(&mut self, left: &mut [f32], right: &mut [f32], frames: usize) {
        for i in 0..frames {
            let s = if self.tail > 0 {
                self.tail -= 1;
                0.5
            } else if self.playing && (self.sounding || self.ready.load(Ordering::Relaxed)) {
                self.sounding = true;
                self.position += 1;
                sound(self.position - 1)
            } else {
                0.0
            };
            left[i] = s;
            right[i] = s;
        }
    }
    fn underrun_frames(&self) -> u64 {
        3
    }
}

/// Past the latch's hold, with the click in the headphones only or nowhere.
fn rig(click: bool) -> Rig {
    let mut s = settings(2, 4);
    s.click.to_cue = click;
    let mut rig = Rig::with(config(2, 4, &[1]), s, Vec::new(), None);
    rig.silence(16_000);
    rig
}

fn give(rig: &mut Rig, song: Box<Script>) {
    assert!(rig.ctl.set_song(Some(song)).is_ok());
}

#[test]
fn the_transport_and_the_click_wait_for_the_song() {
    let mut rig = rig(true);
    let map = TempoMap::new(
        SampleRate::Hz48000,
        &[TempoChange {
            tick: 0,
            milli_bpm: 240_000,
            bend: None,
        }],
        &[MeterChange {
            tick: 0,
            beats: 3,
            unit: 4,
        }],
    )
    .expect("map");
    rig.ctl.set_tempo_map(Some(map.clone())).expect("map");
    let (song, ready, _) = Script::new(false);
    give(&mut rig, song);
    rig.ctl.play().expect("play");
    let heard = rig.silence(6_400);
    assert!(heard.iter().flatten().all(|&s| s == 0.0));
    let clock = rig.ctl.transport_clock().expect("clock");
    assert!(clock.playing && clock.waiting);
    assert_eq!(clock.frame, 0);
    assert_eq!(rig.ctl.status().position, 0);

    ready.store(true, Ordering::Relaxed);
    rig.silence(640);
    let clock = rig.ctl.transport_clock().expect("clock");
    assert!(clock.playing && !clock.waiting);
    assert_eq!(clock.frame, 640 - 64);
    assert_eq!(rig.ctl.status().song_underruns, 3);

    // While sounding: the fade ends inside a block, and song and click both
    // start again at that very frame.
    rig.ctl.locate(12_000 - 500).expect("locate");
    let start = rig.frames;
    let heard = rig.silence(128);
    let clock = rig.ctl.transport_clock().expect("clock");
    assert_eq!(clock.frame, 11_500);
    let began = (start + TAIL as u64) * 1_000_000_000 / 48_000;
    assert!(clock.host_ns.abs_diff(began) < 25_000, "{clock:?}");
    for (i, &s) in heard[0].iter().enumerate() {
        let want = if i < TAIL {
            0.5
        } else {
            sound(11_500 + (i - TAIL) as u64)
        };
        assert_eq!(s, want, "frame {i}");
    }
    let heard = rig.silence(3_200);
    let from = 11_500 + 128 - TAIL as u64;
    let mut click = vec![0.0; 3_200];
    MapClick::new(ClickConfig::default()).render(&map, from as i64, &mut click);
    let loudest = (0..click.len())
        .max_by(|&a, &b| click[a].abs().total_cmp(&click[b].abs()))
        .expect("frames");
    let gain = (heard[2][loudest] - heard[0][loudest]) / click[loudest];
    assert!(gain > 0.1, "no click: {gain}");
    for i in 0..click.len() {
        assert_eq!(heard[0][i], sound(from + i as u64), "speakers, frame {i}");
        let off = heard[2][i] - heard[0][i] - click[i] * gain;
        assert!(off.abs() < 1e-5, "headphones, frame {i}: {off}");
    }

    // Stopped, it holds its place while the song fades out.
    let at = rig.ctl.status().position;
    rig.ctl.stop().expect("stop");
    let heard = rig.silence(192);
    assert_eq!(heard[0][..TAIL], [0.5; TAIL]);
    assert!(heard[0][TAIL..].iter().all(|&s| s == 0.0));
    assert_eq!(rig.ctl.status().position, at);
    let clock = rig.ctl.transport_clock().expect("clock");
    assert!(!clock.playing && !clock.waiting);
}

#[test]
fn a_song_is_replaced_without_a_jump_and_freed_by_the_controller() {
    let mut rig = rig(false);
    // In the middle of plain playing, without a song.
    rig.ctl.play().expect("play");
    rig.silence(640);
    let (first, _, first_dropped) = Script::new(true);
    give(&mut rig, first);
    let heard = rig.silence(640);
    assert_eq!(heard[0][0], sound(640), "takes up the transport");
    assert_eq!(rig.ctl.status().position, 1_280);

    let (second, _, _) = Script::new(true);
    give(&mut rig, second);
    // Neither starts the old one again.
    rig.ctl.play().expect("play");
    let heard = rig.silence(256);
    assert_eq!(heard[0][..TAIL], [0.5; TAIL], "the first one's fade-out");
    let silent = heard[0][TAIL..].iter().take_while(|&&s| s == 0.0).count();
    assert_eq!(silent, 28, "to the end of the block");
    assert_eq!(heard[0][128], sound(1_280), "the second goes on from there");
    assert!(
        !first_dropped.load(Ordering::Relaxed),
        "freed on the audio side"
    );
    rig.ctl.free_songs();
    assert!(first_dropped.load(Ordering::Relaxed));

    // Taken away while stopped: the plain transport from the same place.
    rig.ctl.stop().expect("stop");
    rig.silence(192);
    let at = rig.ctl.status().position;
    assert!(rig.ctl.set_song(None).is_ok());
    rig.ctl.play().expect("play");
    let heard = rig.silence(640);
    assert!(heard[0].iter().all(|&s| s == 0.0));
    assert_eq!(rig.ctl.status().position, at + 640);
    assert_eq!(rig.ctl.status().song_underruns, 0);
}

#[test]
fn a_song_nobody_takes_is_given_back() {
    let mut rig = Rig::new(config(2, 4, &[]));
    let back = (0..100).find_map(|_| rig.ctl.set_song(Some(Script::new(true).0)).err());
    assert!(back.expect("full at some point").is_some());
    rig.silence(64);
    assert!(rig.ctl.set_song(None).is_ok());
}

#[test]
fn a_take_starts_only_once_the_song_moves() {
    let mut rig = rig(false);
    let (song, ready, _) = Script::new(false);
    give(&mut rig, song);
    rig.ctl.locate(5_000).expect("locate");
    rig.silence(64);
    let path = temp_path("song_take");
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    rig.ctl.arm(&path, &spec).expect("arm");
    rig.silence(64);
    rig.ctl.play().expect("play");
    // Before and after the audio thread has seen Play.
    assert!(matches!(rig.ctl.punch_in(), Err(RecordError::NotApplied)));
    rig.silence(64);
    assert!(matches!(rig.ctl.punch_in(), Err(RecordError::NotApplied)));
    ready.store(true, Ordering::Relaxed);
    rig.silence(64);
    rig.ctl.punch_in().expect("moving");
    rig.silence(640);
    assert!(rig.ctl.status().recording);
    rig.ctl.punch_out().expect("punch out");
    rig.silence(64);
    assert!(rig.ctl.service_capture().expect("finalize").is_some());
    let take = read_bwf_wav(&path).expect("read");
    let _ = std::fs::remove_file(&path);
    assert_eq!(take.spec.time_reference, 5_064);
    assert_eq!(take.channels[0].len(), 640);
}

/// 240 quarter notes a minute in 3/4: a beat is 12000 frames.
fn waltz() -> TempoMap {
    let tempo = TempoChange {
        tick: 0,
        milli_bpm: 240_000,
        bend: None,
    };
    let meter = MeterChange {
        tick: 0,
        beats: 3,
        unit: 4,
    };
    TempoMap::new(SampleRate::Hz48000, &[tempo], &[meter]).expect("map")
}

/// Blocks of 64 with the frame count on the inputs, so that a take tells when
/// it was captured.
fn counted(rig: &mut Rig, frames: usize) -> Vec<Vec<f32>> {
    let first = rig.frames;
    let input: Vec<f32> = (0..frames as u64).map(|i| (first + i) as f32).collect();
    rig.run(&[input.clone(), input], frames)
}

fn arm(rig: &mut Rig, name: &str) -> std::path::PathBuf {
    let path = temp_path(name);
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    rig.ctl.arm(&path, &spec).expect("arm");
    rig.silence(64);
    path
}

#[test]
fn a_take_and_the_transport_start_together_after_the_count_in() {
    // Not whole blocks, and also before the song starts.
    for (from, count_in) in [(0, 36_000), (36_000, 12_345), (7, 1), (5_000, 0)] {
        let mut rig = rig(true);
        let map = waltz();
        rig.ctl.set_tempo_map(Some(map.clone())).expect("map");
        let (song, _, _) = Script::new(true);
        give(&mut rig, song);
        let path = arm(&mut rig, "count_in");
        rig.ctl.start_take(from, count_in).expect("start");
        let began = rig.frames;
        let frames = (count_in as usize + 6_400).next_multiple_of(64);
        let half = (count_in as usize / 128) * 64;
        let mut heard = counted(&mut rig, half);
        if half > 0 {
            let status = rig.ctl.status();
            assert!(status.playing && !status.recording);
            assert_eq!(status.position, from);
            assert_eq!(rig.ctl.count_in_frames(), count_in - half as u64);
            assert!(rig.ctl.transport_clock().expect("clock").waiting);
            assert!(rig.ctl.service_capture().expect("not refused").is_none());
        }
        for (all, more) in heard.iter_mut().zip(counted(&mut rig, frames - half)) {
            all.extend(more);
        }
        assert!(rig.ctl.status().recording);
        assert_eq!(rig.ctl.count_in_frames(), 0);

        // The song from the frame the count-in ends, and one unbroken click.
        let count = count_in as usize;
        assert!(heard[0][..count].iter().all(|&s| s == 0.0));
        for (i, &s) in heard[0][count..].iter().enumerate() {
            assert_eq!(s, sound(from + i as u64), "speakers, frame {i}");
        }
        let mut click = vec![0.0; frames];
        MapClick::new(ClickConfig::default()).render(
            &map,
            from as i64 - count_in as i64,
            &mut click,
        );
        let loudest = (0..frames)
            .max_by(|&a, &b| click[a].abs().total_cmp(&click[b].abs()))
            .expect("frames");
        if click[loudest] != 0.0 {
            let gain = (heard[2][loudest] - heard[0][loudest]) / click[loudest];
            assert!(gain > 0.1, "no click: {gain}");
            for i in 0..frames {
                let off = heard[2][i] - heard[0][i] - click[i] * gain;
                assert!(off.abs() < 1e-5, "headphones, frame {i}: {off}");
            }
        }

        rig.ctl.punch_out().expect("punch out");
        rig.silence(64);
        assert!(rig.ctl.service_capture().expect("finalize").is_some());
        let take = read_bwf_wav(&path).expect("read");
        let _ = std::fs::remove_file(&path);
        assert_eq!(take.spec.time_reference, from);
        assert_eq!(take.channels[0].len(), frames - count);
        assert_eq!(take.channels[0][0], (began + count_in) as f32);
    }
}

/// For what is played on keys, which needs no input and no muting.
#[test]
fn the_transport_starts_after_a_count_in_without_a_take() {
    let mut rig = rig(true);
    rig.ctl.set_tempo_map(Some(waltz())).expect("map");
    let (song, _, _) = Script::new(true);
    give(&mut rig, song);
    rig.silence(64);
    rig.ctl.start_counted(36_000, 640).expect("start");
    rig.silence(320);
    assert!(rig.ctl.status().playing && !rig.ctl.settled());
    assert_eq!(rig.ctl.count_in_frames(), 320);
    assert!(rig.ctl.start_counted(0, 0).is_err(), "it is starting");
    let heard = counted(&mut rig, 960);
    assert!(heard[0][..320].iter().all(|&s| s == 0.0));
    assert_eq!(heard[0][320], sound(36_000));
    let status = rig.ctl.status();
    assert!(rig.ctl.settled() && status.playing && !status.recording);
    assert_eq!((status.position, status.refused_punch_ins), (36_640, 0));
}

#[test]
fn a_take_that_waits_for_the_song_starts_as_it_moves() {
    let mut rig = rig(false);
    let (song, ready, _) = Script::new(false);
    give(&mut rig, song);
    let path = arm(&mut rig, "count_in_late");
    rig.ctl.start_take(9_000, 640).expect("start");
    counted(&mut rig, 6_400);
    let status = rig.ctl.status();
    assert!(status.playing && !status.recording);
    assert_eq!(status.position, 9_000);
    assert!(rig.ctl.service_capture().expect("not refused").is_none());
    ready.store(true, Ordering::Relaxed);
    let moved = rig.frames;
    counted(&mut rig, 640);
    rig.ctl.punch_out().expect("punch out");
    rig.silence(64);
    assert!(rig.ctl.service_capture().expect("finalize").is_some());
    let take = read_bwf_wav(&path).expect("read");
    let _ = std::fs::remove_file(&path);
    assert_eq!(take.spec.time_reference, 9_000);
    assert_eq!(take.channels[0][0], moved as f32);
}

#[test]
fn a_count_in_can_be_called_off() {
    type Call = fn(&mut Rig);
    let ways: [(&str, Call); 3] = [
        ("stop", |r| r.ctl.stop().expect("stop")),
        ("locate", |r| r.ctl.locate(700).expect("locate")),
        ("punch-out", |r| r.ctl.punch_out().expect("punch out")),
    ];
    for (name, call_off) in ways {
        let mut rig = rig(false);
        let (song, _, _) = Script::new(true);
        give(&mut rig, song);
        let path = arm(&mut rig, "called_off");
        rig.ctl.start_take(4_000, 6_400).expect("start");
        rig.silence(640);
        call_off(&mut rig);
        let heard = rig.silence(12_800);
        assert!(heard.iter().flatten().all(|&s| s == 0.0), "{name}");
        let status = rig.ctl.status();
        assert!(!status.playing && !status.recording, "{name}");
        assert_eq!(status.position, if name == "locate" { 700 } else { 4_000 });
        let refused = rig.ctl.service_capture();
        assert!(matches!(refused, Err(RecordError::Refused)), "{name}");
        // Still armed, so it can start again, or go without leaving a file.
        assert!(rig.ctl.awaiting_punch_in());
        rig.ctl.start_take(0, 64).expect("start again");
        rig.silence(192);
        assert!(rig.ctl.status().recording, "{name}");
        rig.ctl.punch_out().expect("punch out");
        rig.silence(64);
        assert!(rig.ctl.service_capture().expect("finalize").is_some());
        let _ = std::fs::remove_file(&path);
    }

    let mut rig = rig(false);
    let path = arm(&mut rig, "called_off_file");
    rig.ctl.play().expect("play");
    rig.silence(64);
    let refused = rig.ctl.start_take(0, 64);
    assert!(matches!(refused, Err(RecordError::NotApplied)), "playing");
    rig.ctl.stop().expect("stop");
    rig.silence(64);
    rig.ctl.start_take(0, 640).expect("start");
    rig.silence(64);
    rig.ctl.punch_out().expect("punch out");
    rig.silence(64);
    assert!(rig.ctl.service_capture().is_err());
    rig.ctl.disarm().expect("disarm");
    assert!(!path.exists());
}

/// In bars of three, so that the first beat comes round where the third would
/// have been, and in the middle of a block.
#[test]
fn the_click_goes_round_with_the_song() {
    const END: usize = 24_010;
    let map = TempoMap::new(
        SampleRate::Hz48000,
        &[TempoChange {
            tick: 0,
            milli_bpm: 240_000,
            bend: None,
        }],
        &[MeterChange {
            tick: 0,
            beats: 3,
            unit: 4,
        }],
    )
    .expect("map");
    let clicks = |until: Option<usize>| -> Vec<f32> {
        let mut rig = rig(true);
        rig.ctl.set_tempo_map(Some(map.clone())).expect("map");
        let (mut song, _, _) = Script::new(true);
        song.until = until.map(|end| end as u64);
        give(&mut rig, song);
        rig.ctl.play().expect("play");
        let heard = rig.silence(96_000);
        // The song is given to both.
        heard[2].iter().zip(&heard[0]).map(|(h, s)| h - s).collect()
    };
    let (straight, looped) = (clicks(None), clicks(Some(END)));
    // The first block fades in.
    for n in 512..90_000 {
        let want = straight[if n < END + 512 { n } else { n % END }];
        let near = n >= END && n % END < 512;
        assert!(near || (looped[n] - want).abs() < 1e-5, "frame {n}");
    }
    let loudest = |from: usize| {
        let beat = &looped[from..from + 6_000];
        beat.iter().fold(0.0_f32, |most, s| most.max(s.abs()))
    };
    assert!(loudest(END) > 0.05, "a first beat at once");
    assert!((loudest(END) - loudest(2 * END)).abs() < 1e-5);
}

#[test]
fn sections_are_announced_in_the_headphones_only() {
    let map = |rate| {
        let tempo = [TempoChange {
            tick: 0,
            milli_bpm: 240_000,
            bend: None,
        }];
        let meter = [MeterChange {
            tick: 0,
            beats: 4,
            unit: 4,
        }];
        TempoMap::new(rate, &tempo, &meter).expect("map")
    };
    let cues = |rate| {
        let map = map(rate);
        let bar = map.beat_at(0).next_tick * 4;
        let mut cues = SectionCues::new(&map, &[0, 2 * bar], None);
        cues.set_enabled(true);
        cues
    };
    // The second of two bars of 48000 frames announces what follows.
    let (bar, offline) = (48_000, cues(SampleRate::Hz48000));
    let expected = |from: usize, len: usize| {
        let mut out = vec![0.0_f32; len];
        offline.mix_into_cue(from as i64, &mut [&mut out]);
        out
    };

    // The click is off, and the speakers are on.
    let mut rig = rig(false);
    assert!(rig
        .ctl
        .set_section_cues(Some(cues(SampleRate::Hz44100)))
        .is_err());
    rig.ctl
        .set_tempo_map(Some(map(SampleRate::Hz48000)))
        .expect("map");
    rig.ctl
        .set_section_cues(Some(cues(SampleRate::Hz48000)))
        .expect("cues");
    rig.ctl.play().expect("play");
    let heard = rig.silence(bar + 6_400);
    assert_eq!(heard[2], expected(0, bar + 6_400));
    assert_eq!(heard[2], heard[3]);
    assert!(heard[2][bar..].iter().any(|s| s.abs() > 0.1));
    for speaker in [0, 1] {
        assert!(heard[speaker].iter().all(|&s| s == 0.0));
    }

    // A stop fades the chime out within 5 ms.
    rig.ctl.stop().expect("stop");
    let heard = rig.silence(640);
    assert!(heard[2][..100].iter().any(|&s| s != 0.0));
    assert!(heard[2][240..].iter().all(|&s| s == 0.0));

    // Counting in to the new section says which it is.
    let path = temp_path("cue_take");
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    rig.ctl.arm(&path, &spec).expect("arm");
    rig.silence(640);
    rig.ctl
        .start_take(2 * bar as u64, bar as u64)
        .expect("take");
    let heard = rig.silence(bar);
    let want = expected(bar, bar);
    for i in 240..bar {
        assert!((heard[2][i] - want[i]).abs() < 1e-6, "frame {i}");
    }
    assert!(heard[0].iter().all(|&s| s == 0.0));
    let _ = std::fs::remove_file(&path);
}
