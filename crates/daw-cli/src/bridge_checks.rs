//! P2.1 headless coverage: the app's C bridge on the simulated device, stepped
//! block by block, so no hardware and no timing is involved.

use std::ffi::{c_char, CString};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tonewood_dsp::read_bwf_wav;
use tonewood_ffi::*;

use crate::graph_checks::GraphCheck;

const BLOCK_FRAMES: u32 = 128;
const INPUT: f32 = 0.25;

/// The bridge, destroyed on drop.
struct Bridge(*mut TonewoodBridge);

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
        Ok(Self(Box::into_raw(Box::new(bridge))))
    }

    fn step(&self) {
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
    ]
}
