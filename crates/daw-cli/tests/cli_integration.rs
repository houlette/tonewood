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
