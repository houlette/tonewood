//! P2.1 headless coverage: the app's C bridge on the simulated device, so no
//! hardware is involved. All but the song check step it block by block.

use std::ffi::{c_char, CString};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tonewood_dsp::{read_bwf_wav, write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_ffi::*;
use tonewood_project::{Op, Position, Project, PPQ};

use crate::graph_checks::GraphCheck;

const BLOCK_FRAMES: u32 = 128;
const INPUT: f32 = 0.25;

/// The bridge, destroyed on drop, and whether its device only runs when
/// stepped.
struct Bridge(*mut TonewoodBridge, bool);

impl Drop for Bridge {
    fn drop(&mut self) {
        // SAFETY: the only owner.
        unsafe { tonewood_bridge_destroy(self.0) };
    }
}

impl Bridge {
    fn manual() -> Result<Self, String> {
        let options = BridgeOptions {
            simulated: Some(SimOptions {
                manual: true,
                ..SimOptions::default()
            }),
        };
        let bridge = TonewoodBridge::new(options).ok_or("no control thread")?;
        Ok(Self(Box::into_raw(Box::new(bridge)), true))
    }

    fn step(&self) {
        if !self.1 {
            return;
        }
        // SAFETY: live until drop.
        unsafe { &*self.0 }.sim_step(0, |_, _| INPUT);
    }

    fn status(&self) -> Result<TonewoodStatus, String> {
        // SAFETY: zero is a valid status; both pointers are live.
        let mut status: TonewoodStatus = unsafe { std::mem::zeroed() };
        match unsafe { tonewood_status(self.0, &mut status) } {
            TONEWOOD_OK => Ok(status),
            code => Err(format!("status returned {code}")),
        }
    }

    /// Runs the device until `request` is answered with success.
    fn done(&self, what: &str, request: u64) -> Result<TonewoodEvent, String> {
        if request == 0 {
            return Err(format!("{what} was not queued"));
        }
        let start = Instant::now();
        // SAFETY: as above.
        let mut event: TonewoodEvent = unsafe { std::mem::zeroed() };
        while start.elapsed() < Duration::from_secs(10) {
            while unsafe { tonewood_poll_event(self.0, &mut event) } == 1 {
                if event.kind == TONEWOOD_EVENT_RESULT && event.request_id == request {
                    return match event.code {
                        TONEWOOD_CODE_OK => Ok(event),
                        code => Err(format!("{what} answered {code}")),
                    };
                }
            }
            self.step();
            std::thread::sleep(Duration::from_micros(500));
        }
        Err(format!("{what} was never answered"))
    }

    fn open(&self) -> Result<(), String> {
        let uid = CString::new(TONEWOOD_SIMULATED_UID).map_err(|e| e.to_string())?;
        let capture = [0_u32];
        // SAFETY: live arguments.
        let request = unsafe {
            tonewood_open_device(
                self.0,
                uid.as_ptr(),
                48_000,
                BLOCK_FRAMES,
                capture.as_ptr(),
                1,
            )
        };
        self.done("open", request).map(drop)
    }
}

fn meters() -> Result<String, String> {
    let bridge = Bridge::manual()?;
    bridge.open()?;
    bridge.status()?;
    bridge.step();
    let status = bridge.status()?;
    if status.input_peak[..10] != [INPUT; 10] {
        return Err(format!("input peaks {:?}", &status.input_peak[..10]));
    }
    let again = bridge.status()?;
    if again.input_peak.iter().any(|&p| p != 0.0) {
        return Err("a read did not reset the meters".into());
    }
    // Stopped, nothing armed or monitored: the outputs are silent.
    if status.output_peak.iter().any(|&p| p != 0.0) {
        return Err("outputs should be silent".into());
    }
    Ok("raw input peaks exact, held until read, silent outputs read zero".into())
}

fn lifecycle() -> Result<String, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file = std::env::temp_dir().join(format!(
        "tonewood_bridge_{}_{nanos}.wav",
        std::process::id()
    ));
    let path = CString::new(file.to_string_lossy().into_owned()).map_err(|e| e.to_string())?;
    let bridge = Bridge::manual()?;
    bridge.open()?;
    let b = bridge.0;
    let path: *const c_char = path.as_ptr();
    // SAFETY: live bridge and path (here and below).
    bridge.done("arm", unsafe { tonewood_arm(b, path) })?;
    // The input's kind is Unknown, so it counts as a microphone.
    bridge.done("punch in", unsafe { tonewood_punch_in(b) })?;
    let status = bridge.status()?;
    if status.recording != 1 || status.fully_muted != 1 {
        return Err("recording without the speakers muted".into());
    }
    for _ in 0..50 {
        bridge.step();
    }
    let out = bridge.done("punch out", unsafe { tonewood_punch_out(b) })?;
    bridge.done("disarm", unsafe { tonewood_disarm(b) })?;
    bridge.done("close", unsafe { tonewood_close_device(b) })?;
    drop(bridge);

    let wav = read_bwf_wav(&file).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&file);
    let samples = wav?.channels.swap_remove(0);
    if samples.len() as u64 != out.value0 || out.value0 < 50 * u64::from(BLOCK_FRAMES) {
        return Err(format!("{} frames, reported {}", samples.len(), out.value0));
    }
    if samples.iter().any(|&s| s != INPUT) {
        return Err("the take differs from the input".into());
    }
    Ok(format!(
        "open, arm, latched punch-in, {} frames on disk, close, destroy",
        out.value0
    ))
}

/// Two seconds in a song file, played by the bridge and recorded from the
/// outputs, which the device loops back a block later.
fn song() -> Result<String, String> {
    in_folder(song_in)
}

/// The same song recorded into itself, after a count-in, as the app does.
fn take() -> Result<String, String> {
    in_folder(take_in)
}

/// The same song kept after it was played, without recording.
fn keep() -> Result<String, String> {
    in_folder(keep_in)
}

fn in_folder(
    check: impl FnOnce(&std::path::Path) -> Result<String, String>,
) -> Result<String, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "tonewood_bridge_song_{}_{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let result = check(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

const WAIT: Duration = Duration::from_secs(20);

fn c_path(path: &std::path::Path) -> Result<CString, String> {
    CString::new(path.to_string_lossy().into_owned()).map_err(|e| e.to_string())
}

/// A song given to a bridge.
struct Studio {
    bridge: Bridge,
    song: *mut TonewoodSong,
    audio: Vec<f32>,
}

impl Drop for Studio {
    fn drop(&mut self) {
        // SAFETY: the only owner.
        unsafe { tonewood_song_close(self.song) };
    }
}

impl Studio {
    fn wait(&self, what: &str, done: &dyn Fn(&TonewoodStatus) -> bool) -> Result<(), String> {
        let start = Instant::now();
        while start.elapsed() < WAIT {
            if done(&self.bridge.status()?) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Err(format!("never {what}"))
    }
}

fn studio(dir: &std::path::Path) -> Result<Studio, String> {
    let audio: Vec<f32> = (0..96_000_u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 16) as f32 / 131_072.0 - 0.25)
        .collect();
    let (source, bundle) = (dir.join("take.wav"), dir.join("Play.songproj"));
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    write_bwf_wav(&source, &spec, &[&audio]).map_err(|e| e.to_string())?;
    {
        let mut project = Project::create(&bundle, "Play").map_err(|e| e.to_string())?;
        let take = project
            .adopt_take(&source, "take", WAIT)
            .map_err(|e| e.to_string())?;
        let clip = Op::AddClip {
            part: project.song().parts[0].id,
            lane: None,
            take,
            at: Position::in_song(0),
            source_offset_frames: 0,
            length_frames: audio.len() as u64,
        };
        project.apply("Clip", &[clip]).map_err(|e| e.to_string())?;
        project.checkpoint(WAIT).map_err(|e| e.to_string())?;
    }

    let options = BridgeOptions {
        simulated: Some(SimOptions {
            loopback: true,
            ..SimOptions::default()
        }),
    };
    let bridge = TonewoodBridge::new(options).ok_or("no control thread")?;
    let bridge = Bridge(Box::into_raw(Box::new(bridge)), false);
    let b = bridge.0;
    let (uid, name) = (
        CString::new(TONEWOOD_SIMULATED_UID).map_err(|e| e.to_string())?,
        CString::new("line").map_err(|e| e.to_string())?,
    );
    let bundle = c_path(&bundle)?;
    // SAFETY: live bridge, song and strings (here and below). A line input, so
    // that recording leaves the speakers on.
    bridge.done("label", unsafe {
        tonewood_set_input_alias(b, uid.as_ptr(), 0, name.as_ptr(), TONEWOOD_INPUT_LINE)
    })?;
    bridge.open()?;
    let song = unsafe { tonewood_song_open(bundle.as_ptr(), std::ptr::null_mut()) };
    if song.is_null() {
        return Err("the song did not open".into());
    }
    let studio = Studio {
        bridge,
        song,
        audio,
    };
    let given = unsafe { tonewood_set_song(b, song) };
    studio.bridge.done("song", given)?;
    studio.wait("open speakers", &|s| s.latch_reason == TONEWOOD_LATCH_OPEN)?;
    Ok(studio)
}

fn song_in(dir: &std::path::Path) -> Result<String, String> {
    let studio = studio(dir)?;
    let (bridge, audio) = (&studio.bridge, &studio.audio);
    let b = bridge.0;
    let file = dir.join("heard.wav");
    let path = c_path(&file)?;
    // SAFETY: live bridge and strings (here and below).
    bridge.done("play", unsafe { tonewood_play(b) })?;
    // Past the fade-in.
    studio.wait("played", &|s| s.transport_frame > 2_000)?;
    bridge.done("arm", unsafe { tonewood_arm(b, path.as_ptr()) })?;
    bridge.done("punch in", unsafe { tonewood_punch_in(b) })?;
    let from = bridge.status()?.transport_frame;
    studio.wait("played on", &|s| s.transport_frame > from + 24_000)?;
    bridge.done("punch out", unsafe { tonewood_punch_out(b) })?;
    let missed = bridge.status()?.song_missed_frames;

    let heard = read_bwf_wav(&file).map_err(|e| e.to_string())?;
    let at = heard.spec.time_reference as usize;
    let samples = &heard.channels[0][BLOCK_FRAMES as usize..];
    if missed != 0 || audio.get(at..at + samples.len()) != Some(samples) {
        return Err(format!(
            "what is heard from frame {at} differs from the take ({missed} frames late)"
        ));
    }
    Ok(format!(
        "{} frames from a song file, bit for bit on the speakers",
        samples.len()
    ))
}

fn take_in(dir: &std::path::Path) -> Result<String, String> {
    let studio = studio(dir)?;
    let bridge = &studio.bridge;
    let b = bridge.0;
    let done = |result: &TonewoodSongResult| match result.code {
        TONEWOOD_SONG_OK => Ok(()),
        code => Err(format!("the song answered {code}")),
    };
    // SAFETY: zero is a valid result; live bridge, song and strings throughout.
    let mut result: TonewoodSongResult = unsafe { std::mem::zeroed() };
    let path = unsafe { tonewood_song_take_path(studio.song, c"Vocals 1".as_ptr(), &mut result) };
    done(&result)?;
    bridge.done("arm", unsafe { tonewood_arm(b, path) })?;
    bridge.done("take", unsafe { tonewood_start_take(b, 1) })?;
    studio.wait("played", &|s| s.transport_frame > 48_000)?;
    let out = bridge.done("punch out", unsafe { tonewood_punch_out(b) })?;
    bridge.done("stop", unsafe { tonewood_stop(b) })?;
    bridge.done("disarm", unsafe { tonewood_disarm(b) })?;
    let latency = bridge.status()?.latency_frames;
    unsafe {
        let name = c"Vocals 1".as_ptr();
        tonewood_song_add_take(studio.song, path, 1, name, name, latency, &mut result);
        tonewood_string_free(path);
        done(&result)?;
        tonewood_song_save(studio.song, &mut result);
        done(&result)?;
    }
    let saved = tonewood_project::inspect(dir.join("Play.songproj")).map_err(|e| e.to_string())?;
    let song = &saved.document.song;
    let (Some(clip), Some(take)) = (song.clips.last(), song.takes.last()) else {
        return Err("no take in the song".into());
    };
    let file =
        read_bwf_wav(dir.join("Play.songproj").join(&take.file)).map_err(|e| e.to_string())?;
    let heard = &file.channels[0][clip.source_offset_frames as usize..];
    // Past the fade the transport starts with.
    let fade = 2_000;
    if song.clips.len() != 2 || clip.at != Position::in_song(0) || out.value1 != 0 {
        return Err(format!("the take is not at the start: {:?}", clip.at));
    }
    if heard.len() < 40_000 || studio.audio.get(fade..heard.len()) != Some(&heard[fade..]) {
        return Err("the take does not lie with what was heard".into());
    }
    Ok(format!(
        "{} frames counted in, in the song and {latency} frames of latency taken off",
        heard.len()
    ))
}

fn keep_in(dir: &std::path::Path) -> Result<String, String> {
    let studio = studio(dir)?;
    let bridge = &studio.bridge;
    let b = bridge.0;
    // SAFETY: zero is a valid result; live bridge, song and strings throughout.
    let mut result: TonewoodSongResult = unsafe { std::mem::zeroed() };
    let path = unsafe { tonewood_song_take_path(studio.song, c"Vocals 1".as_ptr(), &mut result) };
    if path.is_null() {
        return Err(format!("the song answered {}", result.code));
    }
    bridge.done("play", unsafe { tonewood_play(b) })?;
    studio.wait("played", &|s| s.transport_frame > 48_000)?;
    bridge.done("stop", unsafe { tonewood_stop(b) })?;
    let kept = bridge.done("keep", unsafe { tonewood_keep_played(b, path) })?;
    let latency = u64::from(bridge.status()?.latency_frames);
    unsafe {
        let name = c"Vocals 1".as_ptr();
        let (first, frames) = (kept.value0 + latency, kept.value1 - latency);
        tonewood_song_add_played(
            studio.song,
            b,
            path,
            1,
            1,
            name,
            name,
            kept.value2,
            first,
            frames,
            &mut result,
        );
        tonewood_string_free(path);
        if result.code == TONEWOOD_SONG_OK {
            tonewood_song_save(studio.song, &mut result);
        }
    }
    if result.code != TONEWOOD_SONG_OK {
        return Err(format!("the song answered {}", result.code));
    }
    let saved = tonewood_project::inspect(dir.join("Play.songproj")).map_err(|e| e.to_string())?;
    let song = &saved.document.song;
    let (Some(clip), Some(take)) = (song.clips.last(), song.takes.last()) else {
        return Err("nothing kept in the song".into());
    };
    let file =
        read_bwf_wav(dir.join("Play.songproj").join(&take.file)).map_err(|e| e.to_string())?;
    let heard = &file.channels[0][clip.source_offset_frames as usize..];
    // Past the fade the transport starts with, and before the one it stops with.
    let (from, to) = (2_000, 46_000);
    if song.clips.len() != 2 || clip.at != Position::in_song(0) || kept.value2 != 0 {
        return Err(format!("it is not at the start: {:?}", clip.at));
    }
    if clip.length_frames < to as u64 || studio.audio.get(from..to) != heard.get(from..to) {
        return Err("it does not lie with what was heard".into());
    }
    Ok(format!(
        "{} of {} frames kept without recording, in the song where they were played",
        clip.length_frames,
        file.channels[0].len()
    ))
}

/// A chord on the keyboard, played along with the song while the input is
/// silent, and kept.
fn keys() -> Result<String, String> {
    in_folder(keys_in)
}

fn keys_in(dir: &std::path::Path) -> Result<String, String> {
    let studio = studio(dir)?;
    let bridge = &studio.bridge;
    let b = bridge.0;
    // SAFETY: zero is a valid result; live bridge, song and strings throughout.
    let mut result: TonewoodSongResult = unsafe { std::mem::zeroed() };
    let path = unsafe { tonewood_song_take_path(studio.song, c"Keys 1".as_ptr(), &mut result) };
    if path.is_null() {
        return Err(format!("the song answered {}", result.code));
    }
    // Past the recording, so that only the keys are played.
    let from = 288_000;
    let sent = |code| match code {
        TONEWOOD_OK => Ok(()),
        code => Err(format!("the keyboard answered {code}")),
    };
    let send = |bytes: &[u8]| {
        sent(unsafe { tonewood_simulate_midi(b, bytes.as_ptr(), bytes.len() as u32) })
    };
    // On the app's own keys.
    let play =
        |bytes: &[u8]| sent(unsafe { tonewood_play_midi(b, bytes.as_ptr(), bytes.len() as u32) });
    bridge.done("locate", unsafe { tonewood_locate(b, from) })?;
    bridge.done("click", unsafe {
        tonewood_set_click_routing(b, 0, 0, 0.0, 0.0)
    })?;
    bridge.done("play", unsafe { tonewood_play(b) })?;
    studio.wait("played", &|s| s.transport_frame > from + 24_000)?;
    // A learned knob, the pedal, and a chord held for half a second.
    send(&[0xB0, 21, 99, 0xB0, 64, 127])?;
    let struck = bridge.status()?.transport_frame;
    send(&[0x90, 60, 100])?;
    play(&[0x90, 64, 80])?;
    studio.wait("held", &|s| s.transport_frame > struck + 24_000)?;
    play(&[0x80, 64, 0])?;
    send(&[0x80, 60, 0, 0xB0, 64, 0])?;
    studio.wait("over", &|s| s.transport_frame > struck + 60_000)?;
    bridge.done("stop", unsafe { tonewood_stop(b) })?;
    let kept = bridge.done("keep", unsafe { tonewood_keep_played(b, path) })?;
    if kept.text[0] != 0 {
        return Err("a silent recording was written".into());
    }
    unsafe {
        tonewood_string_free(path);
        let name = c"Keys 1".as_ptr();
        let (at, first, frames) = (kept.value2, kept.value0, kept.value1);
        let none = std::ptr::null();
        tonewood_song_add_played(
            studio.song,
            b,
            none,
            1,
            4,
            name,
            name,
            at,
            first,
            frames,
            &mut result,
        );
        if result.code == TONEWOOD_SONG_OK {
            tonewood_song_save(studio.song, &mut result);
        }
    }
    if result.code != TONEWOOD_SONG_OK {
        return Err(format!("the song answered {}", result.code));
    }
    let saved = tonewood_project::inspect(dir.join("Play.songproj")).map_err(|e| e.to_string())?;
    let song = &saved.document.song;
    let ([clip], 1) = (&song.note_clips[..], song.takes.len()) else {
        return Err("not one clip of notes, and nothing else".into());
    };
    let played: Vec<_> = clip.notes.iter().map(|n| (n.key, n.velocity)).collect();
    let pedal: Vec<_> = (clip.controls.iter())
        .map(|c| (c.controller, c.value))
        .collect();
    if played != [(60, 100), (64, 80)] || pedal != [(64, 127), (64, 0)] {
        return Err(format!("kept {played:?} and {pedal:?}"));
    }
    // 25 frames a tick at 120 bpm. The simulated keyboard and the status are
    // only told apart to within some 50 ms.
    let near = |ticks: i64, frames: u64| (ticks * 25).abs_diff(frames as i64) < 2_400;
    let first = &clip.notes[0];
    if !near(clip.at.tick + first.tick, struck) || !near(first.length_ticks, 24_000) {
        return Err(format!("struck at {struck}, kept as {clip:?}"));
    }
    if song.part(4).and_then(|p| p.instrument.as_ref()).is_none() {
        return Err("nothing plays them".into());
    }
    Ok(
        "a chord on two keyboards and its pedal, in the song where they were played, with a piano"
            .into(),
    )
}

/// A key played after a count-in with nothing armed, then another over it in
/// one second only.
fn notes() -> Result<String, String> {
    in_folder(notes_in)
}

fn notes_in(dir: &std::path::Path) -> Result<String, String> {
    let studio = studio(dir)?;
    let bridge = &studio.bridge;
    let b = bridge.0;
    let play = |bytes: &[u8]| {
        // SAFETY: live bridge and bytes.
        match unsafe { tonewood_play_midi(b, bytes.as_ptr(), bytes.len() as u32) } {
            TONEWOOD_OK => Ok(()),
            code => Err(format!("the keys answered {code}")),
        }
    };
    let second = 48_000;
    // Strikes `key` in the middle of each of the first three seconds, and puts
    // what falls `within` on the keys part.
    let pass = |key: u8, within: std::ops::Range<u64>| {
        // SAFETY: live bridge and song, and zero is a valid result.
        bridge.done("locate", unsafe { tonewood_locate(b, 0) })?;
        bridge.done("start", unsafe { tonewood_start_notes(b, 2) })?;
        for n in 0..3 {
            studio.wait("there", &|s| s.transport_frame > n * second + 20_000)?;
            play(&[0x90, key, 100])?;
            studio.wait("held", &|s| s.transport_frame > n * second + 32_000)?;
            play(&[0x80, key, 0])?;
        }
        studio.wait("over", &|s| s.transport_frame > 3 * second)?;
        let got = bridge.done("end", unsafe { tonewood_end_notes(b) })?;
        bridge.done("stop", unsafe { tonewood_stop(b) })?;
        let latency = bridge.status()?.latency_frames;
        let mut result: TonewoodSongResult = unsafe { std::mem::zeroed() };
        unsafe {
            tonewood_song_add_notes(
                studio.song,
                b,
                4,
                c"Notes".as_ptr(),
                latency,
                got.value2,
                got.value0,
                got.value1,
                within.start,
                within.end,
                &mut result,
            );
            if result.code == TONEWOOD_SONG_OK {
                tonewood_song_save(studio.song, &mut result);
            }
        }
        match result.code {
            TONEWOOD_SONG_OK => Ok(()),
            code => Err(format!("the song answered {code}")),
        }
    };
    pass(60, 0..u64::MAX)?;
    pass(72, second..2 * second)?;
    let saved = tonewood_project::inspect(dir.join("Play.songproj")).map_err(|e| e.to_string())?;
    let song = &saved.document.song;
    let clips = song.note_clips.iter();
    let mut kept: Vec<_> = clips
        .flat_map(|c| c.notes.iter().map(|n| (c.at.tick + n.tick, n.key)))
        .collect();
    kept.sort_unstable();
    // Two beats to the second.
    let seconds: Vec<_> = kept.iter().map(|k| (k.0 / (2 * PPQ), k.1)).collect();
    if seconds != [(0, 60), (1, 72), (2, 60)] || song.takes.len() != 1 {
        return Err(format!("kept {kept:?} and {} takes", song.takes.len()));
    }
    Ok("counted in with nothing armed, and only the chosen second played anew".into())
}

/// A verse and a chorus, played through with the click off.
fn cues() -> Result<String, String> {
    in_folder(cues_in)
}

/// Frames of a bar at 120 bpm.
const BAR: u64 = 96_000;

fn cues_in(dir: &std::path::Path) -> Result<String, String> {
    let bundle = dir.join("Cues.songproj");
    {
        let mut project = Project::create(&bundle, "Cues").map_err(|e| e.to_string())?;
        let arrangement = project.song().arrangements[0].id;
        for (index, name) in ["Verse", "Chorus"].into_iter().enumerate() {
            let section = Op::AddSection {
                arrangement,
                index,
                name: name.into(),
                length_ticks: 2 * 4 * PPQ,
                time_signature: None,
            };
            project
                .apply("Section", &[section])
                .map_err(|e| e.to_string())?;
        }
        project.checkpoint(WAIT).map_err(|e| e.to_string())?;
    }
    let bridge = Bridge::manual()?;
    let b = bridge.0;
    let uid = CString::new(TONEWOOD_SIMULATED_UID).map_err(|e| e.to_string())?;
    let bundle = c_path(&bundle)?;
    // SAFETY: live bridge, song, strings and samples throughout.
    for (channel, role) in [TONEWOOD_OUTPUT_MAINS, TONEWOOD_OUTPUT_HEADPHONES]
        .into_iter()
        .enumerate()
    {
        bridge.done("label", unsafe {
            let name = c"out".as_ptr();
            tonewood_set_output_alias(b, uid.as_ptr(), channel as u32, name, role)
        })?;
    }
    bridge.open()?;
    bridge.done("click", unsafe {
        tonewood_set_click_routing(b, 0, 0, 0.0, 0.0)
    })?;
    // A quarter of a second, at the rate of the system's voices.
    let word: Vec<f32> = (0..5_512).map(|i| (i as f32 * 0.2).sin() * 0.1).collect();
    bridge.done("word", unsafe {
        let text = c"Chorus".as_ptr();
        tonewood_add_cue_word(b, text, 22_050, word.as_ptr(), word.len() as u32)
    })?;

    // The song outlives neither the check nor its folder.
    struct Song(*mut TonewoodSong);
    impl Drop for Song {
        fn drop(&mut self) {
            // SAFETY: the only owner.
            unsafe { tonewood_song_close(self.0) };
        }
    }
    let song = Song(unsafe { tonewood_song_open(bundle.as_ptr(), std::ptr::null_mut()) });
    if song.0.is_null() {
        return Err("the song did not open".into());
    }
    bridge.done("song", unsafe { tonewood_set_song(b, song.0) })?;

    let mut now = 0;
    for kind in [TONEWOOD_CUES_OFF, TONEWOOD_CUES_CHIME, TONEWOOD_CUES_SPOKEN] {
        bridge.done("cues", unsafe { tonewood_set_section_cues(b, kind) })?;
        bridge.done("back", unsafe { tonewood_locate(b, 0) })?;
        bridge.done("play", unsafe { tonewood_play(b) })?;
        // The song may still have to be read, and the status lags behind. Each
        // block here has a time of its own, so only a status that shows it
        // tells of that block, and not of one before or of the last round.
        let start = Instant::now();
        let mut frame = 0;
        while frame == 0 {
            if start.elapsed() > WAIT {
                return Err(format!("cues {kind}: the song never played"));
            }
            now += 1_000_000_000;
            // SAFETY: live until drop.
            unsafe { &*b }.sim_step(now, |_, _| 0.0);
            // A transport that stands still never shows it.
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(1));
                let status = bridge.status()?;
                if status.transport_host_ns == now && status.transport_frame > 0 {
                    // It tells where the block began.
                    frame = status.transport_frame + u64::from(BLOCK_FRAMES);
                    break;
                }
            }
        }
        if frame >= BAR {
            return Err(format!("cues {kind}: only looked from frame {frame} on"));
        }
        // Loudest in the headphones, in each quarter of a beat from the start.
        let mut loudest = [0.0_f32; 48];
        while frame + u64::from(BLOCK_FRAMES) <= 3 * BAR {
            bridge.step();
            let status = bridge.status()?;
            if status.output_peak[0] != 0.0 {
                return Err(format!("the speakers sound at frame {frame}"));
            }
            frame += u64::from(BLOCK_FRAMES);
            // By its last frame: a song may start within a block, and then a
            // beat does, too.
            let slot = &mut loudest[((frame - 1) / (BAR / 16)) as usize];
            *slot = slot.max(status.output_peak[1]);
        }
        bridge.done("stop", unsafe { tonewood_stop(b) })?;
        let heard: Vec<usize> = (0..48).filter(|&i| loudest[i] > 0.02).collect();
        // Beats start at 16, 20, 24 and 28; only the chime for a name rings on.
        let right = match kind {
            TONEWOOD_CUES_OFF => heard.is_empty(),
            _ => {
                heard.iter().all(|i| (16..32).contains(i))
                    && [16, 20, 24, 28].iter().all(|i| heard.contains(i))
            }
        };
        if !right {
            return Err(format!("cues {kind}: heard in quarter beats {heard:?}"));
        }
        // Words are brought to half of full scale; the chime is quieter.
        let spoken = (0.45..0.55).contains(&loudest[16]);
        if (kind == TONEWOOD_CUES_SPOKEN) != spoken {
            return Err(format!("cues {kind}: the name peaks at {}", loudest[16]));
        }
    }
    Ok("a chime or a name in the bar before the chorus, in the headphones only".into())
}

fn check(name: &'static str, result: Result<String, String>) -> GraphCheck {
    let (passed, detail) = match result {
        Ok(detail) => (true, detail),
        Err(detail) => (false, detail),
    };
    GraphCheck {
        name,
        passed,
        detail,
        residual_dbfs: None,
    }
}

pub fn run_bridge_checks() -> Vec<GraphCheck> {
    vec![
        check("session_peak_meters", meters()),
        check("bridge_lifecycle_simulated", lifecycle()),
        check("bridge_song_playback", song()),
        check("bridge_take_in_song", take()),
        check("bridge_keep_what_was_played", keep()),
        check("bridge_keep_played_keys", keys()),
        check("bridge_record_notes", notes()),
        check("bridge_section_cues", cues()),
    ]
}
