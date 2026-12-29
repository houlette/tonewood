//! A bridge driven through its C functions, as the app drives it.

#![allow(dead_code)]

use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tonewood_ffi::*;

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
    pub fn punch_out(&self) -> u64 {
        unsafe { tonewood_punch_out(self.ptr) }
    }
    pub fn disarm(&self) -> u64 {
        unsafe { tonewood_disarm(self.ptr) }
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
