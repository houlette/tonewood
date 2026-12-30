use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use tonewood_dsp::{compute_null_report, read_bwf_wav, DEFAULT_NULL_GATE_DBFS};

fn tmp_path(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("tonewood_cli_{label}_{nanos}.wav"))
}

#[test]
fn daw_cli_verify_json_passes() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let output = Command::new(bin)
        .args(["verify", "--json"])
        .output()
        .expect("failed to execute daw-cli verify");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "daw-cli verify failed\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(stdout.contains("\"passed\":true"), "stdout: {stdout}");
    assert!(stdout.contains("\"unity_passthrough_all_rates\""));
    assert!(stdout.contains("\"parallel_blend_null\""));
    assert!(stdout.contains("\"bwf_float32_roundtrip\""));
    assert!(stdout.contains("\"deterministic_dual_render\""));
}

#[test]
fn daw_cli_render_is_deterministic_and_passthrough_nulls() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let out_a = tmp_path("det_a");
    let out_b = tmp_path("det_b");
    let out_pt = tmp_path("pt");

    let res_a = Command::new(bin)
        .args([
            "render",
            "--output",
            out_a.to_str().unwrap(),
            "--scene",
            "folk-chord",
            "--sample-rate",
            "48000",
            "--duration-secs",
            "0.25",
            "--buffer-size",
            "64",
            "--bit-depth",
            "32f",
            "--time-ref",
            "4800",
            "--json",
        ])
        .output()
        .unwrap();
    let res_b = Command::new(bin)
        .args([
            "render",
            "--output",
            out_b.to_str().unwrap(),
            "--scene",
            "folk-chord",
            "--sample-rate",
            "48000",
            "--duration-secs",
            "0.25",
            "--buffer-size",
            "64",
            "--bit-depth",
            "32f",
            "--time-ref",
            "4800",
            "--json",
        ])
        .output()
        .unwrap();

    assert!(res_a.status.success());
    assert!(res_b.status.success());
    let bytes_a = std::fs::read(&out_a).unwrap();
    let bytes_b = std::fs::read(&out_b).unwrap();
    assert_eq!(bytes_a, bytes_b, "dual renders must be byte-identical");

    // Re-render output A through unity pass-through and verify < -130 dBFS null.
    let res_pt = Command::new(bin)
        .args([
            "render",
            "--input",
            out_a.to_str().unwrap(),
            "--output",
            out_pt.to_str().unwrap(),
            "--blend",
            "0.68",
            "--gain-db",
            "0.0",
        ])
        .output()
        .unwrap();
    assert!(res_pt.status.success());

    let wav_a = read_bwf_wav(&out_a).unwrap();
    let wav_pt = read_bwf_wav(&out_pt).unwrap();
    let _ = std::fs::remove_file(&out_a);
    let _ = std::fs::remove_file(&out_b);
    let _ = std::fs::remove_file(&out_pt);

    assert_eq!(wav_pt.spec.time_reference, 4800);
    for ch in 0..2 {
        let rep = compute_null_report(&wav_a.channels[ch], &wav_pt.channels[ch]);
        assert!(
            rep.passes_gate(DEFAULT_NULL_GATE_DBFS),
            "CLI pass-through ch{ch} residual {} dBFS",
            rep.peak_residual_dbfs
        );
    }
}

#[test]
fn daw_cli_verify_includes_p1_2_graph_gates() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let output = Command::new(bin)
        .args(["verify", "--json"])
        .output()
        .expect("failed to execute daw-cli verify");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "stdout: {stdout}");
    for name in [
        "pdc_dirac_zero_drift",
        "sidechain_pdc_alignment",
        "summing_64f_1000_tracks",
        "parallel_schedule_bit_identical",
    ] {
        let needle = format!("{{\"name\":\"{name}\",\"passed\":true");
        assert!(stdout.contains(&needle), "missing/failed {name}: {stdout}");
    }
    assert!(stdout.contains("drift 0 spl"), "stdout: {stdout}");
}

#[test]
fn daw_cli_graph_bench_reports_128_track_graph() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let output = Command::new(bin)
        .args([
            "graph-bench",
            "--tracks",
            "128",
            "--workers",
            "2",
            "--buffer-size",
            "128",
            "--duration-secs",
            "0.25",
            "--json",
        ])
        .output()
        .expect("failed to execute daw-cli graph-bench");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "stdout: {stdout}");
    assert!(stdout.contains("\"tracks\":128"), "stdout: {stdout}");
    assert!(stdout.contains("\"workers\":2"), "stdout: {stdout}");
    // 128 faders + 32 look-ahead inserts + input + 8 groups + master
    assert!(stdout.contains("\"nodes\":170"), "stdout: {stdout}");
    assert!(
        stdout.contains("\"latency_samples\":97"),
        "stdout: {stdout}"
    );
}

#[test]
fn daw_cli_verify_includes_p1_3_streaming_gates() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let output = Command::new(bin)
        .args(["verify", "--json"])
        .output()
        .expect("failed to execute daw-cli verify");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "stdout: {stdout}");
    for name in [
        "stream_null_f32_pcm24",
        "stream_underrun_telemetry",
        "stream_restart_glitch_free",
        "bwf_capture_time_reference",
        "click_sample_accurate",
        "tap_tempo",
        "memory_budget_128_streams",
    ] {
        let needle = format!("{{\"name\":\"{name}\",\"passed\":true");
        assert!(stdout.contains(&needle), "missing/failed {name}: {stdout}");
    }
}

#[test]
fn daw_cli_click_renders_sample_accurate_grid() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let path = tmp_path("click");
    let output = Command::new(bin)
        .args([
            "click",
            "--output",
            path.to_str().expect("utf8 path"),
            "--bpm",
            "120",
            "--duration-secs",
            "2.0",
            "--json",
        ])
        .output()
        .expect("failed to execute daw-cli click");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "stdout: {stdout}");
    assert!(stdout.contains("\"onsets\":4"), "stdout: {stdout}");
    assert!(
        stdout.contains("\"first_onsets\":[0,24000,48000,72000]"),
        "stdout: {stdout}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn daw_cli_stream_bench_reports_memory_and_underruns() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let output = Command::new(bin)
        .args([
            "stream-bench",
            "--streams",
            "16",
            "--duration-secs",
            "0.5",
            "--json",
        ])
        .output()
        .expect("failed to execute daw-cli stream-bench");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "stdout: {stdout}");
    assert!(stdout.contains("\"streams\":16"), "stdout: {stdout}");
    assert!(stdout.contains("\"resident_bytes\":"), "stdout: {stdout}");
    assert!(stdout.contains("\"underrun_frames\":"), "stdout: {stdout}");
}

#[test]
fn daw_cli_click_creates_the_output_folder() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let dir = tmp_path("click_dir");
    let path = dir.join("nested").join("click.wav");
    let output = Command::new(bin)
        .args([
            "click",
            "--output",
            path.to_str().expect("utf8 path"),
            "--duration-secs",
            "0.1",
        ])
        .output()
        .expect("failed to execute daw-cli click");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(path.is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn daw_cli_verify_includes_monitor_and_midi_gates() {
    let output = Command::new(env!("CARGO_BIN_EXE_daw-cli"))
        .args(["verify", "--json"])
        .output()
        .expect("failed to execute daw-cli verify");
    let stdout = String::from_utf8_lossy(&output.stdout);
    for gate in [
        "monitor_safety_latch",
        "headphone_cue_tilt",
        "comfort_reverb_not_printed",
        "hardware_direct_monitoring",
        "midi_timing_merge",
    ] {
        assert!(
            stdout.contains(&format!("\"name\":\"{gate}\",\"passed\":true")),
            "{gate}: {stdout}"
        );
    }
}

#[test]
fn daw_cli_monitor_renders_latched_mains_and_cue() {
    let mains = tmp_path("mains");
    let cue = tmp_path("cue");
    let output = Command::new(env!("CARGO_BIN_EXE_daw-cli"))
        .args(["monitor", "--mains"])
        .arg(&mains)
        .arg("--cue")
        .arg(&cue)
        .args(["--duration-secs", "1.0", "--arm-secs", "0.5"])
        .output()
        .expect("failed to execute daw-cli monitor");
    assert!(output.status.success(), "{output:?}");
    let m = read_bwf_wav(&mains).expect("mains");
    let c = read_bwf_wav(&cue).expect("cue");
    let _ = std::fs::remove_file(&mains);
    let _ = std::fs::remove_file(&cue);
    // Armed at 0.5 s: mains exactly silent from 5 ms later, cue still playing.
    let closed = 24_000 + 240;
    assert!(m.channels[0][..24_000].iter().any(|&s| s != 0.0));
    assert!(m.channels[0][closed..].iter().all(|&s| s == 0.0));
    assert!(c.channels[0][closed..].iter().any(|&s| s != 0.0));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn hardware_commands_fail_clearly_off_macos() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    for args in [
        &["devices"][..],
        &["io-label"],
        &["tone", "--output", "1"],
        &["latency", "--output", "1", "--input", "1"],
        &["latch-test", "--input", "1"],
        &["record", "--input", "1", "--output-file", "take.wav"],
        &["midi-monitor", "--secs", "1"],
    ] {
        let output = Command::new(bin).args(args).output().expect("daw-cli");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}");
        assert!(stderr.contains("needs macOS"), "{args:?}: {stderr}");
        // Nothing was offered to be played.
        assert!(!String::from_utf8_lossy(&output.stdout).contains("Continue?"));
    }
}

/// Runs on machines with no audio or MIDI devices too.
#[cfg(target_os = "macos")]
#[test]
fn devices_lists_without_hardware() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let output = Command::new(bin).arg("devices").output().expect("daw-cli");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("Audio devices:"));
}

#[test]
fn test_signals_above_minus_20_dbfs_are_rejected_before_anything_opens() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let output = Command::new(bin)
        .args(["tone", "--output", "1", "--level", "-6"])
        .output()
        .expect("daw-cli");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("-20 dBFS"));
}

#[test]
fn daw_cli_project_new_info_check() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let song = tmp_path("project").with_extension("songproj");
    let song_arg = song.to_str().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(bin).args(args).output().expect("daw-cli");
        let text = [out.stdout, out.stderr].concat();
        (
            out.status.success(),
            String::from_utf8_lossy(&text).into_owned(),
        )
    };
    let (ok, text) = run(&["project", "new", song_arg, "--title", "River Song"]);
    assert!(ok, "{text}");
    let (ok, text) = run(&["project", "info", song_arg]);
    assert!(ok && text.contains("River Song"), "{text}");
    assert!(text.contains("Acoustic Guitars"), "{text}");
    let (ok, text) = run(&["project", "check", song_arg]);
    assert!(ok && text.contains("is sound"), "{text}");
    let (ok, _) = run(&["project", "new", song_arg]);
    assert!(!ok, "never replaces a song");

    std::fs::write(song.join("journal/edits.log"), "nonsense\n").unwrap();
    let (ok, text) = run(&["project", "check", song_arg]);
    assert!(!ok && text.contains("problem:"), "{text}");
    std::fs::remove_dir_all(&song).unwrap();
    let (ok, text) = run(&["project", "check", song_arg]);
    assert!(!ok && text.contains("error:"), "{text}");
}

#[test]
fn daw_cli_sampler_plays_a_folder_and_lists_what_is_wrong() {
    let bin = env!("CARGO_BIN_EXE_daw-cli");
    let folder = tmp_path("sampler").with_extension("");
    std::fs::create_dir_all(&folder).unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(bin).current_dir(&folder).args(args).output();
        let output = output.expect("failed to execute daw-cli");
        let text = [output.stdout, output.stderr].concat();
        let text = String::from_utf8_lossy(&text).into_owned();
        (output.status.success(), text)
    };
    let tone = ["render", "--scene", "sine", "--output", "kit/hit.wav"];
    assert!(run(&tone).0);
    let play = ["--notes", "36@0.1", "--output", "out.wav"];
    let (ok, text) = run(&[&["sampler", "--instrument", "kit"], &play[..]].concat());
    assert!(ok && text.contains("1 regions, 1 samples"), "{text}");
    let out = read_bwf_wav(folder.join("out.wav")).unwrap();
    let hit = read_bwf_wav(folder.join("kit/hit.wav")).unwrap();
    let frames = hit.channels[0].len();
    // At velocity 100.
    let gain = (100.0_f32 / 127.0).powi(2);
    for i in 0..frames {
        let off = out.channels[0][4_800 + i] - gain * hit.channels[0][i];
        assert!(off.abs() < 1.0e-6, "frame {i}");
    }

    let sfz = "<region> sample=hit.wav cutoff=99 <region> sample=../out.wav";
    std::fs::write(folder.join("kit/kit.sfz"), sfz).unwrap();
    let (ok, text) = run(&["sampler", "--instrument", "kit/kit.sfz"]);
    assert!(
        ok && text.contains("cutoff") && text.contains("outside"),
        "{text}"
    );
    let (ok, text) = run(&["sampler", "--instrument", "kit/kit.sfz", "--root", "."]);
    assert!(ok && !text.contains("outside"), "{text}");
    let (ok, text) = run(&["sampler", "--instrument", "nowhere"]);
    assert!(!ok && text.contains("error"), "{text}");
    let _ = std::fs::remove_dir_all(&folder);
}
