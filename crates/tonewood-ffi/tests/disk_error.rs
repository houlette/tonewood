//! A take that cannot be written is reported, never answered as saved. The
//! test runs itself again under a file size limit to make writing fail.

#![cfg(target_os = "linux")]

mod common;

use std::process::Command;

use common::*;
use tonewood_ffi::*;

const LIMITED: &str = "TONEWOOD_FILE_LIMITED";

#[test]
fn a_full_disk_fails_the_punch_out() {
    if std::env::var_os(LIMITED).is_none() {
        // With SIGXFSZ ignored, writing past the limit returns an error.
        // Captured, so that the limit does not apply to where output goes.
        let output = Command::new("sh")
            .args(["-c", "trap '' XFSZ; ulimit -f 16; exec \"$0\""])
            .arg(std::env::current_exe().expect("this test"))
            .env(LIMITED, "1")
            .output()
            .expect("run again");
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        assert!(
            output.status.success(),
            "{}\n{}{}",
            output.status,
            text(&output.stdout),
            text(&output.stderr)
        );
        return;
    }
    let dir = temp("disk");
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.open(&[0]);
    let mut block = 0;
    let song = Song::create(&dir.join("Full.songproj"), "Full").expect("create");
    let part = song.json()["song"]["parts"][0]["id"].as_u64().expect("id");
    let file = song.take_path("take");
    bridge.ok(bridge.arm(&file));
    assert_eq!(
        bridge.stepped(bridge.punch_in(), &mut block).code,
        TONEWOOD_CODE_OK
    );
    // Well past the limit, but still in the writer's buffer until punch-out.
    for _ in 0..100 {
        bridge.step(&mut block);
    }
    let out = bridge.stepped(bridge.punch_out(), &mut block);
    assert_eq!(out.code, TONEWOOD_CODE_FILE_ERROR, "{}", text(&out.text));
    let error = bridge.wait_event(TONEWOOD_EVENT_TAKE_ERROR);
    assert!(text(&error.text).contains("take.wav"));
    bridge.ok(bridge.disarm());
    // What reached the disk can go into the song.
    song.add_take(&file, part, 0).expect("added");
    let take = &song.json()["song"]["takes"][0];
    assert!(take["frames"].as_u64().expect("frames") > 1_000);
    bridge.ok(bridge.close());
    let _ = std::fs::remove_dir_all(dir);
}
