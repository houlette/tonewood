//! Commands that drive real hardware: `devices`, `io-label`, `tone`,
//! `latency`, `latch-test`, `midi-monitor` and `record`. They need macOS;
//! elsewhere they fail with a clear error. Channel numbers start at 1.
//!
//! Anything that makes a sound asks for confirmation first, plays on the one
//! named channel only and never above -20 dBFS.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tonewood_dsp::{read_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_kernel::session::{detect_ping, RecordError, SessionStatus};
use tonewood_kernel::{
    midi_input, ClockAnchor, InputAlias, InputKind, IoAliases, LatchReason, MidiMessage,
    OutputAlias, OutputRole, PortAction, MAX_MIDI_PORTS,
};
use tonewood_macos::{pair_uid, DeviceInfo, HardwareConfig, HardwareSession, MidiHub};

const DEFAULT_TONE_DBFS: f64 = -40.0;
const DEFAULT_PING_DBFS: f64 = -30.0;
/// Loudest test signal the engine will produce.
const MAX_SIGNAL_DBFS: f64 = -20.0;
const MIN_PINGS: usize = 10;
const LATENCY_TARGET_MS: f64 = 5.0;

const PERMISSION_HINT: &str = "Every input sample was exactly zero. On macOS this usually means \
the terminal app lacks microphone permission: System Settings > Privacy & Security > Microphone, \
allow your terminal, then quit and reopen it. Also check cables and input gain.";

/// `--flag value` arguments.
struct Args(Vec<(String, Option<String>)>);

impl Args {
    fn parse(args: &[String], switches: &[&str], values: &[&str]) -> Result<Self, String> {
        let mut out = Vec::new();
        let mut iter = args.iter();
        while let Some(flag) = iter.next() {
            if switches.contains(&flag.as_str()) {
                out.push((flag.clone(), None));
            } else if values.contains(&flag.as_str()) {
                let value = iter.next().ok_or_else(|| format!("{flag} needs a value"))?;
                out.push((flag.clone(), Some(value.clone())));
            } else {
                return Err(format!("unrecognized argument '{flag}'"));
            }
        }
        Ok(Self(out))
    }

    fn has(&self, flag: &str) -> bool {
        self.0.iter().any(|(f, _)| f == flag)
    }

    fn get(&self, flag: &str) -> Option<&str> {
        let found = self.0.iter().rev().find(|(f, _)| f == flag);
        found.and_then(|(_, v)| v.as_deref())
    }

    fn number<T: std::str::FromStr>(&self, flag: &str, default: T) -> Result<T, String> {
        match self.get(flag) {
            None => Ok(default),
            Some(v) => v
                .parse()
                .map_err(|_| format!("{flag}: invalid value '{v}'")),
        }
    }

    /// A 1-based channel number, returned 0-based.
    fn channel(&self, flag: &str) -> Result<usize, String> {
        let v = self
            .get(flag)
            .ok_or_else(|| format!("{flag} is required"))?;
        parse_channel(flag, v)
    }

    /// A test signal level in dBFS, as linear amplitude.
    fn level(&self, default: f64) -> Result<(f64, f32), String> {
        let db: f64 = self.number("--level", default)?;
        if !db.is_finite() || db > MAX_SIGNAL_DBFS {
            return Err(format!("--level must not exceed {MAX_SIGNAL_DBFS} dBFS"));
        }
        Ok((db, 10.0_f64.powf(db / 20.0) as f32))
    }

    fn rate(&self) -> Result<SampleRate, String> {
        let hz: u32 = self.number("--rate", 48_000)?;
        SampleRate::try_from_hz(hz).map_err(|e| e.to_string())
    }

    fn aliases_path(&self) -> Result<PathBuf, String> {
        if let Some(path) = self.get("--aliases") {
            return Ok(path.into());
        }
        let home = std::env::var_os("HOME").ok_or("HOME is not set; pass --aliases")?;
        Ok(PathBuf::from(home).join("Library/Application Support/Tonewood/io-aliases.txt"))
    }

    fn aliases(&self) -> Result<IoAliases, String> {
        IoAliases::load(self.aliases_path()?).map_err(|e| e.to_string())
    }
}

fn parse_channel(flag: &str, value: &str) -> Result<usize, String> {
    match value.trim().parse::<usize>() {
        Ok(n) if n >= 1 => Ok(n - 1),
        _ => Err(format!("{flag}: channel numbers start at 1, got '{value}'")),
    }
}

/// The device named by `--device`, or the only one with inputs and outputs.
/// `--mic` names another one to take the inputs from.
fn pick_device(args: &Args) -> Result<DeviceInfo, String> {
    let devices = tonewood_macos::devices().map_err(|e| e.to_string())?;
    choose(&devices, args.get("--device"), args.get("--mic"))
}

fn choose(
    devices: &[DeviceInfo],
    device: Option<&str>,
    mic: Option<&str>,
) -> Result<DeviceInfo, String> {
    let named = |uid: &str| devices.iter().find(|d| d.uid == uid).cloned();
    if let Some(mic) = mic {
        let output = device.ok_or("--mic also needs --device <UID>, the device to play through")?;
        let output = named(output).ok_or_else(|| format!("no device with UID {output}"))?;
        let mic = named(mic).ok_or_else(|| format!("no device with UID {mic}"))?;
        if output.output_channels == 0 || output.input_channels > 0 || mic.input_channels == 0 {
            return Err(format!(
                "--mic joins a device with outputs only and one with inputs; {} has {} in / {} \
                 out and {} has {} in",
                output.name,
                output.input_channels,
                output.output_channels,
                mic.name,
                mic.input_channels
            ));
        }
        return Ok(DeviceInfo {
            uid: pair_uid(&output.uid, &mic.uid),
            name: format!("{} with {}", output.name, mic.name),
            input_channels: mic.input_channels,
            input_latency: mic.input_latency,
            ..output
        });
    }
    let found = match device {
        Some(uid) => named(uid),
        None => {
            let mut duplex = devices
                .iter()
                .filter(|d| d.input_channels > 0 && d.output_channels > 0);
            duplex.next().filter(|_| duplex.next().is_none()).cloned()
        }
    };
    found.ok_or_else(|| {
        "choose a device with --device <UID>, and a mic that is a device of its own with --mic \
         <UID> (see `daw-cli devices`)"
            .to_string()
    })
}

fn channel_in_range(channel: usize, count: u32, what: &str) -> Result<(), String> {
    if channel < count as usize {
        Ok(())
    } else {
        Err(format!(
            "{what} {} does not exist; the device has {count}",
            channel + 1
        ))
    }
}

fn describe_output(aliases: &IoAliases, uid: &str, channel: usize) -> String {
    let alias = aliases.output(uid, channel as u32);
    let name = alias.map_or("unnamed", |a| a.name.as_str());
    let role = aliases.output_role(uid, channel as u32);
    format!("output {} \"{name}\" ({role:?})", channel + 1)
}

fn ask(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    matches!(read, Ok(n) if n > 0) && matches!(line.trim(), "y" | "Y" | "yes")
}

fn confirm_sound(what: &str) -> Result<(), String> {
    println!("{what}");
    println!("TURN YOUR SPEAKERS AND HEADPHONES DOWN FIRST.");
    if ask("Continue?") {
        Ok(())
    } else {
        Err("cancelled; nothing was played".to_string())
    }
}

fn open(args: &Args, device: &DeviceInfo, capture: Vec<usize>) -> Result<HardwareSession, String> {
    let mut config = HardwareConfig::new(device.uid.clone());
    config.sample_rate = args.rate()?;
    config.buffer_frames = args.number("--buffer", 64)?;
    config.capture_inputs = capture;
    config.aliases = args.aliases()?;
    config.worker_threads = args.number("--workers", 0)?;
    let session = HardwareSession::open(config).map_err(|e| e.to_string())?;
    let info = session.info();
    println!(
        "Opened {} at {} Hz, {} frame buffer, {} in / {} out",
        device.name,
        info.sample_rate,
        info.buffer_frames,
        info.input_channels,
        info.output_channels
    );
    Ok(session)
}

/// Polls the session until `ready`, failing on a fault or after `timeout`.
fn wait(
    session: &mut HardwareSession,
    what: &str,
    timeout: Duration,
    mut ready: impl FnMut(&mut HardwareSession, &SessionStatus) -> bool,
) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if let Some(fault) = session.poll() {
            return Err(format!("session stopped: {fault}"));
        }
        let status = session.controller().status();
        if ready(session, &status) {
            return Ok(());
        }
        if start.elapsed() > timeout {
            return Err(format!("timed out waiting for {what}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Waits out the safety latch's start-up hold.
fn wait_until_open(session: &mut HardwareSession) -> Result<(), String> {
    wait(
        session,
        "the outputs to open",
        Duration::from_secs(3),
        |_, s| s.monitor.reason == LatchReason::Open,
    )
}

fn inputs_were_silent(status: &SessionStatus, inputs: &[usize]) -> bool {
    status.input_frames > 0 && inputs.iter().all(|&c| status.live_inputs & (1 << c) == 0)
}

fn devices_cmd() -> Result<(), String> {
    let devices = tonewood_macos::devices().map_err(|e| e.to_string())?;
    println!("Audio devices:");
    if devices.is_empty() {
        println!("  none");
    }
    for d in &devices {
        println!("  {}", d.name);
        println!("    UID: {}", d.uid);
        println!(
            "    {} in / {} out, now {} Hz with {} frames",
            d.input_channels, d.output_channels, d.sample_rate, d.buffer_frames
        );
        println!(
            "    rates {:?}, buffer {}..={} frames",
            d.sample_rates, d.buffer_range.0, d.buffer_range.1
        );
        println!(
            "    reported latency (frames): input {} + output {} (device/safety/stream {:?} {:?})",
            d.input_latency.total(),
            d.output_latency.total(),
            d.input_latency,
            d.output_latency
        );
    }
    println!("MIDI sources:");
    let sources = tonewood_macos::midi_sources().map_err(|e| e.to_string())?;
    if sources.is_empty() {
        println!("  none");
    }
    for s in sources {
        println!("  {} (id {})", s.name, s.id);
    }
    Ok(())
}

/// One `io-label` change.
#[derive(Debug, Default, Clone, PartialEq)]
struct Label {
    channel: usize,
    name: Option<String>,
    kind: Option<InputKind>,
    role: Option<OutputRole>,
}

fn parse_kind(word: &str) -> Result<InputKind, String> {
    match word {
        "mic" => Ok(InputKind::Mic),
        "instrument" => Ok(InputKind::Instrument),
        "line" => Ok(InputKind::Line),
        "digital" => Ok(InputKind::Digital),
        "unknown" => Ok(InputKind::Unknown),
        _ => Err(format!("unknown input kind '{word}'")),
    }
}

fn parse_role(word: &str) -> Result<OutputRole, String> {
    match word {
        "mains" => Ok(OutputRole::Mains),
        "headphones" => Ok(OutputRole::Headphones),
        "other" => Ok(OutputRole::Other),
        "unknown" => Ok(OutputRole::Unknown),
        _ => Err(format!("unknown output role '{word}'")),
    }
}

fn label_input(aliases: &mut IoAliases, uid: &str, label: &Label) {
    let channel = label.channel as u32;
    let mut alias = aliases
        .input(uid, channel)
        .cloned()
        .unwrap_or_else(|| InputAlias {
            name: format!("Input {}", channel + 1),
            kind: InputKind::Unknown,
        });
    if let Some(name) = &label.name {
        alias.name.clone_from(name);
    }
    alias.kind = label.kind.unwrap_or(alias.kind);
    aliases.set_input(uid, channel, alias);
}

fn label_output(aliases: &mut IoAliases, uid: &str, label: &Label) {
    let channel = label.channel as u32;
    let mut alias = aliases
        .output(uid, channel)
        .cloned()
        .unwrap_or_else(|| OutputAlias {
            name: format!("Output {}", channel + 1),
            role: OutputRole::Unknown,
        });
    if let Some(name) = &label.name {
        alias.name.clone_from(name);
    }
    alias.role = label.role.unwrap_or(alias.role);
    aliases.set_output(uid, channel, alias);
}

fn io_label_cmd(args: &[String]) -> Result<(), String> {
    let args = Args::parse(
        args,
        &["--motu-template"],
        &[
            "--device",
            "--mic",
            "--aliases",
            "--input",
            "--output",
            "--name",
            "--kind",
            "--role",
        ],
    )?;
    let device = pick_device(&args)?;
    let path = args.aliases_path()?;
    let mut aliases = args.aliases()?;
    let (input, output) = (args.get("--input"), args.get("--output"));
    if input.is_some() && output.is_some() {
        return Err("label one channel at a time: --input or --output".to_string());
    }
    let name = args.get("--name").map(str::to_string);
    let kind = args.get("--kind").map(parse_kind).transpose()?;
    let role = args.get("--role").map(parse_role).transpose()?;
    if kind.is_some() && input.is_none() || role.is_some() && output.is_none() {
        return Err("--kind goes with --input, --role with --output".to_string());
    }
    let mut changed = args.has("--motu-template");
    if changed {
        aliases.apply_motu_ultralite_mk3_template(&device.uid);
    }
    if let Some(v) = input {
        let channel = parse_channel("--input", v)?;
        channel_in_range(channel, device.input_channels, "input")?;
        let label = Label {
            channel,
            name,
            kind,
            role,
        };
        label_input(&mut aliases, &device.uid, &label);
        changed = true;
    } else if let Some(v) = output {
        let channel = parse_channel("--output", v)?;
        channel_in_range(channel, device.output_channels, "output")?;
        let label = Label {
            channel,
            name,
            kind,
            role,
        };
        label_output(&mut aliases, &device.uid, &label);
        changed = true;
    }
    if changed {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        aliases.save(&path).map_err(|e| e.to_string())?;
        println!("Saved {}", path.display());
    }
    println!("{} ({})", device.name, device.uid);
    for ch in 0..device.input_channels {
        let name = aliases
            .input(&device.uid, ch)
            .map_or("", |a| a.name.as_str());
        let kind = aliases.input_kind(&device.uid, ch);
        println!("  input  {:>2}  {:<12} {name}", ch + 1, format!("{kind:?}"));
    }
    for ch in 0..device.output_channels {
        let name = aliases
            .output(&device.uid, ch)
            .map_or("", |a| a.name.as_str());
        let role = aliases.output_role(&device.uid, ch);
        println!("  output {:>2}  {:<12} {name}", ch + 1, format!("{role:?}"));
    }
    Ok(())
}

fn tone_cmd(args: &[String]) -> Result<(), String> {
    let args = Args::parse(
        args,
        &[],
        &[
            "--device",
            "--mic",
            "--aliases",
            "--output",
            "--level",
            "--secs",
            "--freq",
            "--rate",
            "--buffer",
        ],
    )?;
    let output = args.channel("--output")?;
    let (db, amplitude) = args.level(DEFAULT_TONE_DBFS)?;
    let secs: f64 = args.number("--secs", 2.0)?;
    if !(0.2..=10.0).contains(&secs) {
        return Err("--secs must be between 0.2 and 10".to_string());
    }
    let freq: f64 = args.number("--freq", 440.0)?;
    if !(50.0..=5_000.0).contains(&freq) {
        return Err("--freq must be between 50 and 5000".to_string());
    }
    let device = pick_device(&args)?;
    channel_in_range(output, device.output_channels, "output")?;
    let described = describe_output(&args.aliases()?, &device.uid, output);
    confirm_sound(&format!(
        "A {freq} Hz tone will play for {secs} s on {described} at {db} dBFS."
    ))?;
    let mut session = open(&args, &device, Vec::new())?;
    wait_until_open(&mut session)?;
    let frames = (secs * f64::from(session.info().sample_rate)) as u64;
    session
        .controller()
        .start_tone(&[output], freq, amplitude, frames)
        .map_err(|e| e.to_string())?;
    wait(
        &mut session,
        "the tone to finish",
        Duration::from_secs_f64(secs + 3.0),
        |s, _| !s.controller().tone_playing(),
    )?;
    std::thread::sleep(Duration::from_millis(100));
    println!("Done.");
    Ok(())
}

/// Round trips in samples: minimum, median and maximum.
fn summarize(lags: &[usize]) -> Option<(usize, f64, usize)> {
    let mut sorted = lags.to_vec();
    sorted.sort_unstable();
    let (&min, &max) = (sorted.first()?, sorted.last()?);
    let mid = sorted.len() / 2;
    let median = if sorted.len() % 2 == 1 {
        sorted[mid] as f64
    } else {
        (sorted[mid - 1] + sorted[mid]) as f64 / 2.0
    };
    Some((min, median, max))
}

fn latency_cmd(args: &[String]) -> Result<(), String> {
    let args = Args::parse(
        args,
        &[],
        &[
            "--device",
            "--mic",
            "--aliases",
            "--output",
            "--input",
            "--level",
            "--count",
            "--rate",
            "--buffer",
            "--workers",
        ],
    )?;
    let output = args.channel("--output")?;
    let input = args.channel("--input")?;
    let (db, amplitude) = args.level(DEFAULT_PING_DBFS)?;
    let count: usize = args.number("--count", MIN_PINGS)?;
    if !(MIN_PINGS..=1_000).contains(&count) {
        return Err(format!("--count must be between {MIN_PINGS} and 1000"));
    }
    let device = pick_device(&args)?;
    channel_in_range(output, device.output_channels, "output")?;
    channel_in_range(input, device.input_channels, "input")?;
    let described = describe_output(&args.aliases()?, &device.uid, output);
    confirm_sound(&format!(
        "Connect a cable from {described} to input {}. {count} short clicks will be sent at \
         {db} dBFS.",
        input + 1
    ))?;
    let mut session = open(&args, &device, Vec::new())?;
    wait_until_open(&mut session)?;
    let rate = f64::from(session.info().sample_rate);
    let ms = |samples: f64| samples * 1_000.0 / rate;
    let mut lags = Vec::new();
    for i in 1..=count {
        session
            .controller()
            .start_ping(output, input, amplitude)
            .map_err(|e| e.to_string())?;
        let mut capture = None;
        wait(&mut session, "the ping", Duration::from_secs(3), |s, _| {
            capture = s.controller().ping_capture();
            capture.is_some()
        })?;
        match capture.as_deref().and_then(detect_ping) {
            Some(found) => {
                println!(
                    "  ping {i:>2}: {} samples = {:.3} ms (match {:.2}, {:.1} dBFS{})",
                    found.lag,
                    ms(found.lag as f64),
                    found.correlation,
                    found.level_dbfs,
                    if found.inverted { ", inverted" } else { "" }
                );
                lags.push(found.lag);
            }
            None => println!("  ping {i:>2}: not found"),
        }
    }
    let status = session.controller().status();
    let info = session.info();
    let Some((min, median, max)) = summarize(&lags) else {
        if inputs_were_silent(&status, &[input]) {
            println!("{PERMISSION_HINT}");
        }
        return Err(format!(
            "no ping found on input {}: check the cable runs from output {} to it, its gain, \
             and that CueMix is not in the way",
            input + 1,
            output + 1
        ));
    };
    println!(
        "Round trip at {} Hz / {} frames: median {median} samples = {:.3} ms",
        info.sample_rate,
        info.buffer_frames,
        ms(median)
    );
    println!(
        "  min {min} / max {max} samples, spread {} samples ({:.3} ms), {}/{count} found",
        max - min,
        ms((max - min) as f64),
        lags.len()
    );
    println!(
        "  device reports {} samples; overloads {}",
        info.reported_round_trip(info.buffer_frames),
        status.overloads
    );
    let verdict = if ms(median) <= LATENCY_TARGET_MS {
        "within"
    } else {
        "ABOVE"
    };
    println!("  {verdict} the {LATENCY_TARGET_MS:.1} ms target");
    if lags.len() < count {
        return Err(format!("only {} of {count} pings were found", lags.len()));
    }
    Ok(())
}

fn latch_test_cmd(args: &[String]) -> Result<(), String> {
    let args = Args::parse(
        args,
        &[],
        &[
            "--device",
            "--mic",
            "--aliases",
            "--input",
            "--level",
            "--rate",
            "--buffer",
        ],
    )?;
    let input = args.channel("--input")?;
    let (db, amplitude) = args.level(DEFAULT_TONE_DBFS)?;
    let device = pick_device(&args)?;
    channel_in_range(input, device.input_channels, "input")?;
    let aliases = args.aliases()?;
    let kind = aliases.input_kind(&device.uid, input as u32);
    if !kind.can_feed_back() {
        return Err(format!(
            "input {} is labelled {kind:?}; the latch acts on Mic and Unknown inputs",
            input + 1
        ));
    }
    let mains: Vec<usize> = (0..device.output_channels)
        .filter(|&c| aliases.output_role(&device.uid, c) == OutputRole::Mains)
        .map(|c| c as usize)
        .collect();
    if mains.is_empty() {
        return Err("label your speaker outputs first: io-label --output N --role mains".into());
    }
    println!(
        "WARNING: CueMix direct monitoring is mixed inside the MOTU and software cannot mute it.\n\
         Remove the microphone from the CueMix main mix before going on."
    );
    let outputs: Vec<String> = mains
        .iter()
        .map(|&c| describe_output(&aliases, &device.uid, c))
        .collect();
    confirm_sound(&format!(
        "A quiet {db} dBFS tone will play in {}. The microphone on input {} is armed but never \
         sent to the speakers.",
        outputs.join(" and "),
        input + 1
    ))?;
    let mut session = open(&args, &device, vec![input])?;
    wait_until_open(&mut session)?;
    session
        .controller()
        .start_tone(&mains, 440.0, amplitude, u64::MAX)
        .map_err(|e| e.to_string())?;
    let mut passed = ask("1. Do you hear the quiet tone in your speakers?");

    session
        .controller()
        .arm_without_recording()
        .map_err(|e| e.to_string())?;
    let armed = Instant::now();
    wait(&mut session, "the mute", Duration::from_secs(2), |_, s| {
        s.monitor.engaged && s.monitor.fully_muted
    })?;
    println!(
        "   Armed: status {:?}, fully muted (seen within {} ms)",
        session.controller().status().monitor.reason,
        armed.elapsed().as_millis()
    );
    passed &= ask("2. Are the speakers now silent?");

    session.controller().disarm().map_err(|e| e.to_string())?;
    let disarmed = Instant::now();
    wait(&mut session, "the hold", Duration::from_secs(2), |_, s| {
        s.monitor.reason == LatchReason::Open
    })?;
    println!(
        "   Disarmed: outputs open again after {} ms (250 ms hold, 20 ms fade)",
        disarmed.elapsed().as_millis()
    );
    passed &= ask("3. Did the tone come back after a short moment?");

    session
        .controller()
        .stop_probe()
        .map_err(|e| e.to_string())?;
    std::thread::sleep(Duration::from_millis(200));
    if passed {
        println!("Latch test PASSED.");
        Ok(())
    } else {
        Err("latch test FAILED: note which answer was 'no'".to_string())
    }
}

fn record_cmd(args: &[String]) -> Result<(), String> {
    let args = Args::parse(
        args,
        &["--monitor"],
        &[
            "--device",
            "--mic",
            "--aliases",
            "--input",
            "--output-file",
            "--secs",
            "--rate",
            "--buffer",
        ],
    )?;
    let inputs = args
        .get("--input")
        .ok_or("--input is required")?
        .split(',')
        .map(|v| parse_channel("--input", v))
        .collect::<Result<Vec<_>, _>>()?;
    let file = PathBuf::from(
        args.get("--output-file")
            .ok_or("--output-file is required")?,
    );
    if file.exists() {
        return Err(format!("{} already exists", file.display()));
    }
    let secs: f64 = args.number("--secs", 10.0)?;
    if !(0.5..=600.0).contains(&secs) {
        return Err("--secs must be between 0.5 and 600".to_string());
    }
    let device = pick_device(&args)?;
    for &c in &inputs {
        channel_in_range(c, device.input_channels, "input")?;
    }
    let mut session = open(&args, &device, inputs.clone())?;
    wait_until_open(&mut session)?;
    if args.has("--monitor") {
        for &c in &inputs {
            session
                .controller()
                .set_monitored(c, true)
                .map_err(|e| e.to_string())?;
        }
        println!("Monitoring in the headphones (a mic never reaches the speakers).");
    }
    let rate = SampleRate::try_from_hz(session.info().sample_rate).map_err(|e| e.to_string())?;
    let spec = WavSpec::new(rate, inputs.len() as u16, WavBitDepth::Float32);
    session
        .controller()
        .arm(&file, &spec)
        .map_err(|e| e.to_string())?;
    let mut refusal = None;
    let waited = wait(
        &mut session,
        "punch-in",
        Duration::from_secs(2),
        |s, _| match s.controller().punch_in() {
            Ok(()) => true,
            Err(RecordError::NotApplied | RecordError::NotMuted) => false,
            Err(e) => {
                refusal = Some(e.to_string());
                true
            }
        },
    );
    if let Err(e) = waited.and_then(|()| refusal.map_or(Ok(()), Err)) {
        // Removes the empty take file.
        let _ = session.controller().disarm();
        return Err(format!("punch-in failed: {e}"));
    }
    println!("Recording {secs} s... (speakers are muted if a mic is armed)");
    let start = Instant::now();
    let mut fault = None;
    let mut layout = None;
    while start.elapsed().as_secs_f64() < secs && fault.is_none() {
        // A fault can finalize the take before `poll` reports it.
        layout = layout.or(session
            .controller()
            .service_capture()
            .map_err(|e| e.to_string())?);
        fault = session.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    let controller = session.controller();
    controller.punch_out().map_err(|e| e.to_string())?;
    let finishing = Instant::now();
    while layout.is_none() {
        layout = controller.service_capture().map_err(|e| e.to_string())?;
        if finishing.elapsed() > Duration::from_secs(5) {
            return Err("the take was not finalized".to_string());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    // Refused only while the audio thread has yet to see the punch-out.
    while controller.disarm().is_err() && finishing.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = controller.status();
    let take = read_bwf_wav(&file).map_err(|e| e.to_string())?;
    let frames = take.channels.first().map_or(0, Vec::len);
    let rate = take.spec.sample_rate.as_f64();
    println!(
        "Wrote {}: {frames} frames = {:.2} s, overloads {}",
        file.display(),
        frames as f64 / rate,
        status.overloads
    );
    for (channel, &input) in take.channels.iter().zip(&inputs) {
        let peak = channel.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
        println!(
            "  input {}: peak {:.1} dBFS",
            input + 1,
            20.0 * f64::from(peak).log10()
        );
    }
    if inputs_were_silent(&status, &inputs) {
        println!("{PERMISSION_HINT}");
    }
    if status.overloads > 0 {
        println!(
            "WARNING: the device reported {} overload(s) during this session; the take may \
             contain a dropout. Listen to it before keeping it.",
            status.overloads
        );
    }
    match fault {
        Some(fault) => Err(format!(
            "session stopped: {fault}. The take up to that point was saved"
        )),
        None => Ok(()),
    }
}

fn midi_monitor_cmd(args: &[String]) -> Result<(), String> {
    let args = Args::parse(args, &[], &["--secs"])?;
    let secs: f64 = args.number("--secs", f64::INFINITY)?;
    let (ports, mut merger) = midi_input(MAX_MIDI_PORTS, 1_024, 4_096, 48_000);
    let hub = MidiHub::start(ports).map_err(|e| e.to_string())?;
    println!("Listening; press Ctrl-C to stop. Clock and active sensing are only counted.");
    let start = Instant::now();
    let mut names = BTreeMap::new();
    let mut clocks = BTreeMap::new();
    let mut reset_ports = BTreeSet::new();
    let mut last_report = Instant::now();
    while start.elapsed().as_secs_f64() < secs {
        while let Some(change) = hub.next_change() {
            match change {
                PortAction::Connect { port, source } => {
                    println!("+ port {}: {} connected", port.0 + 1, source.name);
                    names.insert(port.0, source.name);
                }
                PortAction::Disconnect { port, source } => {
                    println!("- port {}: {} disconnected", port.0 + 1, source.name);
                }
            }
        }
        // Everything up to now is due.
        let now = ClockAnchor {
            host_ns: tonewood_macos::host_time_ns(),
            sample_time: 0,
        };
        for event in merger.collect(now, 0, 1) {
            let port = event.port.0;
            if matches!(
                event.message,
                MidiMessage::Clock | MidiMessage::ActiveSensing
            ) {
                *clocks.entry(port).or_insert(0_u64) += 1;
                continue;
            }
            let name = names.get(&port).map_or("?", String::as_str);
            if event.reset {
                // A reset is 32 messages; say so once.
                if reset_ports.insert(port) {
                    println!(
                        "          port {} {name}: all notes off (port reset)",
                        port + 1
                    );
                }
                continue;
            }
            reset_ports.remove(&port);
            println!(
                "{:8.3} s  port {} {name}: {:?}",
                start.elapsed().as_secs_f64(),
                port + 1,
                event.message
            );
        }
        if last_report.elapsed() > Duration::from_secs(2) {
            last_report = Instant::now();
            for (port, n) in std::mem::take(&mut clocks) {
                println!("          port {}: {n} clock/sensing messages", port + 1);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// Runs `command` if it is a hardware command.
pub fn run(command: &str, args: &[String]) -> Option<Result<(), String>> {
    Some(match command {
        "devices" => Args::parse(args, &[], &[]).and_then(|_| devices_cmd()),
        "io-label" => io_label_cmd(args),
        "tone" => tone_cmd(args),
        "latency" => latency_cmd(args),
        "latch-test" => latch_test_cmd(args),
        "record" => record_cmd(args),
        "midi-monitor" => midi_monitor_cmd(args),
        _ => return None,
    })
}

pub const USAGE: &str = "\
Hardware commands (macOS only; channel numbers start at 1):
  daw-cli devices
  daw-cli io-label [--device UID] [--motu-template]
                   [--input N [--name S] [--kind mic|instrument|line|digital|unknown]]
                   [--output N [--name S] [--role mains|headphones|other|unknown]]
  daw-cli tone --output N [--level -40] [--secs 2] [--freq 440]
  daw-cli latency --output N --input M [--level -30] [--count 10] [--workers 0]
  daw-cli latch-test --input M [--level -40]
  daw-cli record --input M[,M..] --output-file PATH [--secs 10] [--monitor]
  daw-cli midi-monitor [--secs S]
  Audio commands also take --device UID, --mic UID (a mic that is a device of its own, such as
  the Mac's), --rate 48000, --buffer 64 and --aliases PATH.";

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Args {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        Args::parse(&list, &[], &["--level", "--output"]).expect("parse")
    }

    #[test]
    fn levels_are_capped_and_channels_start_at_one() {
        assert_eq!(args(&[]).level(-40.0).expect("default").1, 0.01);
        assert!((args(&["--level", "-20"]).level(-40.0).expect("max").1 - 0.1).abs() < 1e-9);
        for bad in ["-19.9", "0", "nan", "inf", "loud"] {
            assert!(args(&["--level", bad]).level(-40.0).is_err(), "{bad}");
        }
        assert_eq!(args(&["--output", "1"]).channel("--output"), Ok(0));
        assert!(args(&["--output", "0"]).channel("--output").is_err());
        assert!(args(&[]).channel("--output").is_err());
    }

    #[test]
    fn labels_edit_only_what_was_given() {
        let mut aliases = IoAliases::new();
        let mut label = Label {
            channel: 0,
            kind: Some(InputKind::Mic),
            ..Label::default()
        };
        label_input(&mut aliases, "d", &label);
        assert_eq!(aliases.input("d", 0).expect("set").name, "Input 1");
        label.kind = None;
        label.name = Some("Vocal".into());
        label_input(&mut aliases, "d", &label);
        assert_eq!(aliases.input_kind("d", 0), InputKind::Mic);
        assert_eq!(aliases.input("d", 0).expect("set").name, "Vocal");
        label.role = Some(OutputRole::Mains);
        label_output(&mut aliases, "d", &label);
        assert_eq!(aliases.output_role("d", 0), OutputRole::Mains);
    }

    #[test]
    fn a_mic_of_its_own_joins_an_output() {
        let device = |uid: &str, inputs, outputs| DeviceInfo {
            uid: uid.into(),
            input_channels: inputs,
            output_channels: outputs,
            ..DeviceInfo::default()
        };
        let mac = [device("mic", 1, 0), device("speakers", 0, 2)];
        let pair = choose(&mac, Some("speakers"), Some("mic")).expect("joined");
        assert_eq!(pair.uid, pair_uid("speakers", "mic"));
        assert_eq!((pair.input_channels, pair.output_channels), (1, 2));
        assert!(choose(&mac, None, None).is_err(), "neither does both");
        assert!(choose(&mac, None, Some("mic")).is_err());
        assert!(choose(&mac, Some("mic"), Some("speakers")).is_err());
        assert!(choose(&mac, Some("speakers"), Some("gone")).is_err());

        let with_motu = [mac[0].clone(), mac[1].clone(), device("motu", 10, 14)];
        assert_eq!(
            choose(&with_motu, None, None).expect("only one").uid,
            "motu"
        );
        assert!(choose(&with_motu, Some("motu"), Some("mic")).is_err());
    }

    #[test]
    fn latency_summary() {
        assert_eq!(summarize(&[]), None);
        assert_eq!(summarize(&[200, 198, 199]), Some((198, 199.0, 200)));
        assert_eq!(summarize(&[10, 13]), Some((10, 11.5, 13)));
    }
}
