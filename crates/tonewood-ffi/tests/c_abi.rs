//! The C header matches the Rust definitions, and C (and on macOS Swift) can
//! use it with the static library.

use std::mem::{offset_of, size_of};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use tonewood_ffi::*;

const DIR: &str = env!("CARGO_MANIFEST_DIR");

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tonewood_cabi_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn run(command: &mut Command) -> String {
    let output = command.output().expect("start");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    assert!(
        output.status.success(),
        "{command:?} failed:\n{}{}",
        text(&output.stdout),
        text(&output.stderr)
    );
    text(&output.stdout)
}

#[test]
fn header_is_generated_from_the_current_sources() {
    let config = cbindgen::Config::from_file(format!("{DIR}/cbindgen.toml")).expect("config");
    let bindings = cbindgen::Builder::new()
        .with_crate(DIR)
        .with_config(config)
        .generate()
        .expect("generate");
    let mut generated = Vec::new();
    bindings.write(&mut generated);
    let path = format!("{DIR}/include/tonewood.h");
    if std::env::var_os("TONEWOOD_WRITE_HEADER").is_some() {
        std::fs::write(&path, &generated).expect("write header");
    }
    let checked_in = std::fs::read(&path).expect("header");
    assert!(
        checked_in == generated,
        "include/tonewood.h is out of date; see the comment at its top"
    );
    let header = String::from_utf8(checked_in).expect("UTF-8");
    let uid = format!("#define TONEWOOD_SIMULATED_UID \"{TONEWOOD_SIMULATED_UID}\"");
    assert!(header.contains(&uid), "cbindgen.toml has another UID");

    // Every exported function is declared (cbindgen skips what macros make).
    let source = ["lib.rs", "song.rs"]
        .map(|f| std::fs::read_to_string(format!("{DIR}/src/{f}")).expect("source"))
        .concat();
    let mut exported = 0;
    for after in source.split("#[no_mangle]").skip(1) {
        let name = after.split("fn ").nth(1).and_then(|s| s.split('(').next());
        let name = name.expect("function name");
        assert!(
            header.contains(&format!("{name}(")),
            "{name} is not declared"
        );
        exported += 1;
    }
    assert!(exported >= 42, "found only {exported} functions");
}

/// `(name, offset, size)` of every field, and the struct's size.
macro_rules! layout {
    ($type:ident: $($field:ident),*) => {{
        let value: $type = unsafe { std::mem::zeroed() };
        let fields = vec![$((
            stringify!($field),
            offset_of!($type, $field),
            std::mem::size_of_val(&value.$field),
        )),*];
        (stringify!($type), size_of::<$type>(), fields)
    }};
}

#[test]
fn c_sees_the_same_layout() {
    let structs = [
        layout!(TonewoodStatus: sequence, transport_frame, transport_host_ns, callbacks,
            capture_dropped_frames, events_dropped, midi_events, midi_dropped, song_missed_frames,
            snapshot_generation, state, fault, sample_rate_hz, buffer_frames, input_channels,
            output_channels, overloads, latch_reason, latency_frames, count_in, playing, recording, armed, latch_engaged,
            fully_muted, hardware_direct_mic_risk, simulated, punch_in_pending,
            aliases_pending, waiting, reserved, input_peak, output_peak),
        layout!(TonewoodEvent: request_id, value0, value1, value2, kind, code, text),
        layout!(TonewoodSnapshot: generation, device_count, midi_port_count, alias_count,
            reserved),
        layout!(TonewoodDevice: uid, name, input_channels, output_channels, sample_rates,
            min_buffer_frames, max_buffer_frames, sample_rate_hz, buffer_frames, simulated),
        layout!(TonewoodMidiPort: source_id, port, connected, name),
        layout!(TonewoodAlias: device_uid, name, direction, channel, kind_or_role),
        layout!(TonewoodSongResult: code, text),
        layout!(TonewoodSaveStatus: unsaved, state, reserved, text),
        layout!(TonewoodPlace: bar_part, bar, beat, beats),
    ];
    let mut program = String::from(
        "#include <stddef.h>\n#include <stdio.h>\n#include \"tonewood.h\"\nint main(void) {\n",
    );
    let mut expected = String::new();
    for (name, size, fields) in &structs {
        // No padding anywhere, so this also shows that no field is left out.
        let sum: usize = fields.iter().map(|f| f.2).sum();
        assert_eq!(sum, *size, "{name}: a field is missing from this test");
        program += &format!("  printf(\"{name} %zu\\n\", sizeof({name}));\n");
        expected += &format!("{name} {size}\n");
        for (field, offset, width) in fields {
            program += &format!(
                "  printf(\"{field} %zu %zu\\n\", offsetof({name}, {field}), \
                 sizeof((({name} *)0)->{field}));\n"
            );
            expected += &format!("{field} {offset} {width}\n");
        }
    }
    program += "  return 0;\n}\n";
    let dir = scratch("layout");
    let source = dir.join("layout.c");
    std::fs::write(&source, program).expect("write");
    let binary = dir.join("layout");
    run(cc().arg(&source).arg("-o").arg(&binary));
    assert_eq!(run(&mut Command::new(&binary)), expected);
    let _ = std::fs::remove_dir_all(dir);
}

fn cc() -> Command {
    let mut cc = Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".into()));
    cc.args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-I"])
        .arg(format!("{DIR}/include"));
    cc
}

/// Asks cargo for the static library of the current sources, built as the app
/// gets it: without RealtimeSanitizer, even when the tests run with it. On
/// macOS its runtime is a dylib the static library cannot carry. The separate
/// target directory keeps the two builds from replacing each other's objects.
/// Built once for all tests: cargo puts the file in place anew each time, and
/// another test may be about to link it.
fn static_library() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(build_static_library)
}

fn build_static_library() -> PathBuf {
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("unsanitized");
    let output = run(Command::new(env!("CARGO"))
        .current_dir(DIR)
        .env_remove("RTSAN_ENABLE")
        .args(["build", "--profile", "test", "--lib", "-p", "tonewood-ffi"])
        .arg("--message-format=json")
        .arg("--target-dir")
        .arg(target));
    let path = output
        .split('"')
        .find(|s| s.ends_with("libtonewood_ffi.a"))
        .expect("cargo reports the static library");
    PathBuf::from(path)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_c_program_links_and_runs() {
    let library = static_library();
    let dir = scratch("smoke");
    let binary = dir.join("smoke");
    let mut cc = cc();
    cc.arg(format!("{DIR}/tests/c/smoke.c"))
        .arg(library)
        .arg("-o")
        .arg(&binary);
    if cfg!(target_os = "macos") {
        for framework in ["CoreAudio", "CoreMIDI", "CoreFoundation"] {
            cc.args(["-framework", framework]);
        }
        cc.args(["-lobjc", "-liconv"]);
    } else {
        cc.args(["-lpthread", "-ldl", "-lm"]);
    }
    run(&mut cc);
    assert_eq!(run(&mut Command::new(&binary)), "ok\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(target_os = "macos")]
#[test]
fn swift_imports_the_module() {
    if Command::new("swiftc").arg("--version").output().is_err() {
        eprintln!("skipped: no swiftc");
        return;
    }
    let dir = scratch("swift");
    // Alone in its directory, so the dylib beside it is not picked instead.
    std::fs::copy(static_library(), dir.join("libtonewood_ffi.a")).expect("copy");
    let binary = dir.join("smoke");
    run(Command::new("swiftc")
        .arg("-I")
        .arg(Path::new(DIR).join("include"))
        .arg("-L")
        .arg(&dir)
        .arg(format!("{DIR}/tests/c/smoke.swift"))
        .args(["-lobjc", "-liconv", "-o"])
        .arg(&binary));
    assert_eq!(run(&mut Command::new(&binary)), "ok\n");
    let _ = std::fs::remove_dir_all(dir);
}
