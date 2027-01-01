//! A bridge driven through its C functions, as the app drives it.

#![allow(dead_code)]

use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::time::{Duration, Instant};

use serde_json::Value;
use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_ffi::*;
use tonewood_project::{Op, Position, Project};

pub const PATIENCE: Duration = Duration::from_secs(20);

pub fn cstr(s: &str) -> CString {
    CString::new(s).expect("no NUL")
}

pub fn path(p: &Path) -> CString {
    cstr(p.to_str().expect("UTF-8"))
}

pub fn text(chars: &[std::ffi::c_char]) -> String {
    // SAFETY: the bridge always terminates its strings.
    unsafe { CStr::from_ptr(chars.as_ptr()) }
        .to_str()
        .expect("UTF-8")
        .to_string()
}

pub fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tonewood_ffi_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

pub struct Bridge {
    pub ptr: *mut TonewoodBridge,
    /// Events read so far and not yet claimed.
    seen: RefCell<Vec<TonewoodEvent>>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: the test is done with it.
            unsafe { tonewood_bridge_destroy(self.ptr) };
        }
    }
}

impl Bridge {
    pub fn new(simulated: SimOptions) -> Self {
        let bridge = TonewoodBridge::new(BridgeOptions {
            simulated: Some(simulated),
        })
        .expect("bridge");
        Self::wrap(Box::into_raw(Box::new(bridge)))
    }

    pub fn paced() -> Self {
        Self::new(SimOptions::default())
    }

    /// Advanced only by [`Bridge::step`].
    pub fn manual() -> Self {
        Self::new(SimOptions {
            manual: true,
            ..SimOptions::default()
        })
    }

    pub fn wrap(ptr: *mut TonewoodBridge) -> Self {
        assert!(!ptr.is_null());
        Self {
            ptr,
            seen: RefCell::default(),
        }
    }

    pub fn rust(&self) -> &TonewoodBridge {
        // SAFETY: live until drop.
        unsafe { &*self.ptr }
    }

    pub fn destroy(mut self) {
        // SAFETY: last use.
        assert_eq!(unsafe { tonewood_bridge_destroy(self.ptr) }, TONEWOOD_OK);
        self.ptr = std::ptr::null_mut();
    }

    pub fn poll(&self) -> Option<TonewoodEvent> {
        // SAFETY: zero is a valid event, and both pointers are live.
        unsafe {
            let mut event: TonewoodEvent = std::mem::zeroed();
            (tonewood_poll_event(self.ptr, &mut event) == 1).then_some(event)
        }
    }

    pub fn status(&self) -> TonewoodStatus {
        // SAFETY: as above.
        unsafe {
            let mut status: TonewoodStatus = std::mem::zeroed();
            assert_eq!(tonewood_status(self.ptr, &mut status), TONEWOOD_OK);
            status
        }
    }

    pub fn wait_status(
        &self,
        what: &str,
        done: impl Fn(&TonewoodStatus) -> bool,
    ) -> TonewoodStatus {
        let start = Instant::now();
        loop {
            let status = self.status();
            if done(&status) {
                return status;
            }
            assert!(start.elapsed() < PATIENCE, "never saw: {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// As the app plays its own keys.
    pub fn play_midi(&self, bytes: &[u8]) {
        // SAFETY: a live bridge and bytes.
        let sent = unsafe { tonewood_play_midi(self.ptr, bytes.as_ptr(), bytes.len() as u32) };
        assert_eq!(sent, TONEWOOD_OK);
    }

    /// Runs so many silent blocks on the clock that MIDI is stamped with.
    pub fn live_blocks(&self, count: usize) {
        for _ in 0..count {
            let now = tonewood_host_time_ns();
            assert!(self.rust().sim_step(now, |_, _| 0.0));
        }
    }

    /// The first unclaimed event that `wanted` accepts, calling `meanwhile`
    /// while there is none.
    pub fn wait_event_with(
        &self,
        wanted: impl Fn(&TonewoodEvent) -> bool,
        mut meanwhile: impl FnMut(),
    ) -> TonewoodEvent {
        let start = Instant::now();
        loop {
            while let Some(event) = self.poll() {
                self.seen.borrow_mut().push(event);
            }
            let found = self.seen.borrow().iter().position(&wanted);
            if let Some(i) = found {
                return self.seen.borrow_mut().remove(i);
            }
            assert!(start.elapsed() < PATIENCE, "no such event");
            meanwhile();
            std::thread::sleep(Duration::from_micros(500));
        }
    }

    pub fn wait_event(&self, kind: u32) -> TonewoodEvent {
        self.wait_event_with(|e| e.kind == kind, || {})
    }

    /// Whether an unclaimed result for `request` has arrived.
    pub fn answered(&self, request: u64) -> bool {
        while let Some(event) = self.poll() {
            self.seen.borrow_mut().push(event);
        }
        self.seen
            .borrow()
            .iter()
            .any(|e| e.kind == TONEWOOD_EVENT_RESULT && e.request_id == request)
    }

    pub fn result_with(&self, request: u64, meanwhile: impl FnMut()) -> TonewoodEvent {
        assert_ne!(request, 0, "refused at the door");
        self.wait_event_with(
            |e| e.kind == TONEWOOD_EVENT_RESULT && e.request_id == request,
            meanwhile,
        )
    }

    pub fn result(&self, request: u64) -> TonewoodEvent {
        self.result_with(request, || {})
    }

    #[track_caller]
    pub fn ok(&self, request: u64) -> TonewoodEvent {
        let event = self.result(request);
        assert_eq!(event.code, TONEWOOD_CODE_OK, "{}", text(&event.text));
        event
    }

    #[track_caller]
    pub fn code(&self, request: u64, code: i32) {
        let event = self.result(request);
        assert_eq!(event.code, code, "{}", text(&event.text));
    }

    pub fn open_request(&self, uid: &str, rate: u32, buffer: u32, capture: &[u32]) -> u64 {
        let uid = cstr(uid);
        // SAFETY: live arguments.
        unsafe {
            tonewood_open_device(
                self.ptr,
                uid.as_ptr(),
                rate,
                buffer,
                capture.as_ptr(),
                capture.len() as u32,
            )
        }
    }

    pub fn open(&self, capture: &[u32]) {
        self.ok(self.open_request(TONEWOOD_SIMULATED_UID, 48_000, 128, capture));
    }

    pub fn input_alias(&self, channel: u32, kind: u32) -> u64 {
        let (uid, name) = (cstr(TONEWOOD_SIMULATED_UID), cstr("in"));
        // SAFETY: live arguments.
        unsafe { tonewood_set_input_alias(self.ptr, uid.as_ptr(), channel, name.as_ptr(), kind) }
    }

    pub fn output_alias(&self, channel: u32, role: u32) -> u64 {
        let (uid, name) = (cstr(TONEWOOD_SIMULATED_UID), cstr("out"));
        // SAFETY: live arguments.
        unsafe { tonewood_set_output_alias(self.ptr, uid.as_ptr(), channel, name.as_ptr(), role) }
    }

    /// Input 0 as `kind`, outputs 10 and 11 as headphones.
    pub fn label(&self, kind: u32) {
        self.ok(self.input_alias(0, kind));
        self.ok(self.output_alias(10, TONEWOOD_OUTPUT_HEADPHONES));
        self.ok(self.output_alias(11, TONEWOOD_OUTPUT_HEADPHONES));
    }

    pub fn play(&self) -> u64 {
        // SAFETY: live bridge (here and below).
        unsafe { tonewood_play(self.ptr) }
    }
    pub fn stop(&self) -> u64 {
        unsafe { tonewood_stop(self.ptr) }
    }
    pub fn locate(&self, frame: u64) -> u64 {
        unsafe { tonewood_locate(self.ptr, frame) }
    }
    pub fn arm(&self, file: &Path) -> u64 {
        let file = path(file);
        unsafe { tonewood_arm(self.ptr, file.as_ptr()) }
    }
    pub fn punch_in(&self) -> u64 {
        unsafe { tonewood_punch_in(self.ptr) }
    }
    pub fn start_take(&self, count_in: u32) -> u64 {
        unsafe { tonewood_start_take(self.ptr, count_in) }
    }
    pub fn start_notes(&self, count_in: u32) -> u64 {
        unsafe { tonewood_start_notes(self.ptr, count_in) }
    }
    pub fn end_notes(&self) -> u64 {
        unsafe { tonewood_end_notes(self.ptr) }
    }
    pub fn give(&self, song: &Song) -> u64 {
        unsafe { tonewood_set_song(self.ptr, song.0) }
    }
    pub fn give_without(&self, song: &Song, part: u64, from: u64, to: u64) -> u64 {
        unsafe { tonewood_set_song_without(self.ptr, song.0, part, 48_000, from, to) }
    }
    pub fn give_looped(&self, song: &Song, part: u64, from: u64, to: u64) -> u64 {
        unsafe { tonewood_set_song_looped(self.ptr, song.0, part, 48_000, from, to) }
    }
    pub fn punch_out(&self) -> u64 {
        unsafe { tonewood_punch_out(self.ptr) }
    }
    pub fn disarm(&self) -> u64 {
        unsafe { tonewood_disarm(self.ptr) }
    }
    pub fn keep(&self, file: &Path) -> u64 {
        let file = path(file);
        unsafe { tonewood_keep_played(self.ptr, file.as_ptr()) }
    }
    pub fn refresh(&self) -> u64 {
        unsafe { tonewood_refresh_devices(self.ptr) }
    }
    pub fn close(&self) -> u64 {
        unsafe { tonewood_close_device(self.ptr) }
    }

    /// One 128-frame block of a manual device, with a ramp on every input.
    pub fn step(&self, block: &mut u64) {
        let host_ns = *block * 1_000_000;
        self.rust().sim_step(host_ns, |_, frame| ramp(frame));
        *block += 1;
    }

    /// The result of `request`, running the device meanwhile.
    pub fn stepped(&self, request: u64, block: &mut u64) -> TonewoodEvent {
        self.result_with(request, || self.step(block))
    }
}

pub fn ramp(frame: u64) -> f32 {
    (frame % 1000) as f32 / 2048.0
}

/// A song file through the C functions.
pub struct Song(pub *mut TonewoodSong);

impl Drop for Song {
    fn drop(&mut self) {
        // SAFETY: the test is done with it.
        unsafe { tonewood_song_close(self.0) };
    }
}

pub type Answer = Result<(), (i32, String)>;

pub fn answer(call: impl FnOnce(*mut TonewoodSongResult)) -> Answer {
    // SAFETY: zero is a valid result.
    let mut result: TonewoodSongResult = unsafe { std::mem::zeroed() };
    result.code = -1;
    call(&mut result);
    match result.code {
        TONEWOOD_SONG_OK => Ok(()),
        code => Err((code, text(&result.text))),
    }
}

impl Song {
    pub fn create(file: &Path, title: &str) -> Result<Self, (i32, String)> {
        let (file, title) = (path(file), cstr(title));
        let mut song = null_mut();
        // SAFETY: live arguments (here and below).
        let said = answer(|r| unsafe {
            song = tonewood_song_create(file.as_ptr(), title.as_ptr(), r);
        });
        assert_eq!(said.is_ok(), !song.is_null());
        said.map(|()| Self(song))
    }

    pub fn open(file: &Path) -> Result<Self, (i32, String)> {
        let file = path(file);
        let mut song = null_mut();
        let said = answer(|r| unsafe { song = tonewood_song_open(file.as_ptr(), r) });
        assert_eq!(said.is_ok(), !song.is_null());
        said.map(|()| Self(song))
    }

    pub fn edit(&self, label: &str, ops: &str) -> Answer {
        let (label, ops) = (cstr(label), cstr(ops));
        answer(|r| unsafe { tonewood_song_edit(self.0, label.as_ptr(), ops.as_ptr(), r) })
    }

    pub fn drag(&self, gesture: &str, label: &str, ops: &str) -> Answer {
        let (gesture, label, ops) = (cstr(gesture), cstr(label), cstr(ops));
        let (gesture, label, ops) = (gesture.as_ptr(), label.as_ptr(), ops.as_ptr());
        answer(|r| unsafe { tonewood_song_drag(self.0, gesture, label, ops, r) })
    }

    /// What the EQ of `part` does from 20 Hz to 20 kHz.
    pub fn eq_curve(&self, part: u64) -> Result<[f32; 31], i32> {
        let mut db = [f32::NAN; 31];
        let code =
            unsafe { tonewood_song_eq_curve(self.0, part, 20.0, 20_000.0, db.as_mut_ptr(), 31) };
        (code == TONEWOOD_OK).then_some(db).ok_or(code)
    }

    pub fn end_drag(&self) {
        unsafe { tonewood_song_end_drag(self.0) }
    }

    pub fn undo(&self, redo: u32) -> Answer {
        answer(|r| unsafe { tonewood_song_undo(self.0, redo, r) })
    }

    /// A new file for a take.
    pub fn take_path(&self, name: &str) -> PathBuf {
        let name = cstr(name);
        let mut file = null_mut();
        answer(|r| unsafe { file = tonewood_song_take_path(self.0, name.as_ptr(), r) })
            .expect("a free name");
        // SAFETY: live until freed.
        unsafe {
            let path = CStr::from_ptr(file).to_str().expect("UTF-8").into();
            tonewood_string_free(file);
            path
        }
    }

    pub fn add_take(&self, file: &Path, part: u64, latency: u32) -> Answer {
        let (file, name, label) = (path(file), cstr("Take"), cstr("Recorded"));
        answer(|r| unsafe {
            tonewood_song_add_take(
                self.0,
                file.as_ptr(),
                part,
                name.as_ptr(),
                label.as_ptr(),
                latency,
                r,
            );
        })
    }

    pub fn add_punched(&self, file: &Path, part: u64, latency: u32, from: u64, to: u64) -> Answer {
        let (file, name, label) = (path(file), cstr("Punched"), cstr("Punched in"));
        answer(|r| unsafe {
            tonewood_song_add_punched(
                self.0,
                file.as_ptr(),
                part,
                name.as_ptr(),
                label.as_ptr(),
                latency,
                from,
                to,
                r,
            );
        })
    }

    pub fn add_looped(&self, file: &Path, part: u64, latency: u32, from: u64, to: u64) -> Answer {
        let (file, name, label) = (path(file), cstr("Looped"), cstr("Punched in"));
        answer(|r| unsafe {
            tonewood_song_add_looped(
                self.0,
                file.as_ptr(),
                part,
                name.as_ptr(),
                label.as_ptr(),
                latency,
                from,
                to,
                r,
            );
        })
    }

    pub fn choose(&self, take: u64, from: u64, to: u64) -> Answer {
        let label = cstr("Chosen");
        answer(|r| unsafe {
            tonewood_song_choose_take(self.0, label.as_ptr(), take, from, to, r);
        })
    }

    /// What `keep` answered with, at `at`.
    pub fn add_played(&self, file: &Path, part: u64, at: u64, first: u64, frames: u64) -> Answer {
        let (file, name, label) = (path(file), cstr("Played"), cstr("Kept"));
        answer(|r| unsafe {
            tonewood_song_add_played(
                self.0,
                std::ptr::null(),
                file.as_ptr(),
                part,
                part,
                name.as_ptr(),
                label.as_ptr(),
                at,
                first,
                frames,
                r,
            );
        })
    }

    pub fn save(&self) -> Answer {
        answer(|r| unsafe { tonewood_song_save(self.0, r) })
    }

    pub fn json(&self) -> Value {
        // SAFETY: the string is live until freed.
        unsafe {
            let json = tonewood_song_json(self.0);
            let value = serde_json::from_slice(CStr::from_ptr(json).to_bytes()).expect("JSON");
            tonewood_string_free(json);
            value
        }
    }

    pub fn save_status(&self) -> TonewoodSaveStatus {
        // SAFETY: zero is a valid status.
        unsafe {
            let mut status = std::mem::zeroed();
            assert_eq!(tonewood_song_save_status(self.0, &mut status), TONEWOOD_OK);
            status
        }
    }

    pub fn wait_saved(&self) {
        let start = Instant::now();
        while self.save_status().state != TONEWOOD_SAVE_SAVED {
            assert!(start.elapsed() < PATIENCE, "never saved");
            std::thread::yield_now();
        }
    }

    pub fn place(&self, rate: u32, frame: f64) -> TonewoodPlace {
        let mut place = TonewoodPlace::default();
        let code = unsafe { tonewood_song_place(self.0, rate, frame, &mut place) };
        assert_eq!(code, TONEWOOD_OK);
        place
    }

    pub fn bars(&self, first: i64) -> [u32; 4] {
        let mut beats = [0; 4];
        let code = unsafe { tonewood_song_bars(self.0, first, beats.as_mut_ptr(), 4) };
        assert_eq!(code, TONEWOOD_OK);
        beats
    }
}

/// Not silent, and different everywhere.
pub fn recording(frames: usize) -> Vec<f32> {
    let mut state = 1_u32;
    (0..frames)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as f32 / 65_536.0 * 0.5 - 0.25
        })
        .collect()
}

/// A song in `dir` whose first part plays `audio` from frame 0.
pub fn recorded_song(dir: &Path, name: &str, audio: &[f32], rate: SampleRate) -> PathBuf {
    let file = dir.join(format!("{name}.songproj"));
    let source = dir.join(format!("{name}.wav"));
    let spec = WavSpec::new(rate, 1, WavBitDepth::Float32);
    write_bwf_wav(&source, &spec, &[audio]).expect("write");
    let mut project = Project::create(&file, name).expect("create");
    let take = project.adopt_take(&source, name, PATIENCE).expect("adopt");
    let clip = Op::AddClip {
        part: project.song().parts[0].id,
        lane: None,
        take,
        at: Position::in_song(0),
        source_offset_frames: 0,
        length_frames: audio.len() as u64,
    };
    project.apply("Clip added", &[clip]).expect("clip");
    project.checkpoint(PATIENCE).expect("saved");
    file
}
