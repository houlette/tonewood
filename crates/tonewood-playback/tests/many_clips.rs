//! A thousand clips under the open-file limits a Mac gives a process. The
//! limit is lowered in a child process, so no other test sees it.

mod common;

use std::process::Command;

use common::*;
use tonewood_playback::PlayerConfig;

const CHILD: &str = "TONEWOOD_MANY_CLIPS";
const CLIPS: usize = 1000;

/// A thousand takes, each with its own file, piled up to 200 deep across
/// eight sources.
fn song() -> Rig {
    let mut rig = Rig::new("many");
    let lanes: Vec<_> = (0..8).map(|i| rig.lane(i / 2, 500)).collect();
    for i in 0..CLIPS {
        let take = rig.take(&[vec![(1 + i % 7) as f32 / 1024.0; 2000]]);
        // Two hundred start together every 1200 frames.
        let tick = 48 * (i / 200) as i64;
        rig.clip(i % 8 / 2, Some(lanes[i % 8]), take, tick);
    }
    rig
}

#[test]
#[ignore = "run in a child process by a_thousand_clips_play_under_low_file_limits"]
fn many_clips_child() {
    let Ok(cap) = std::env::var(CHILD) else {
        return;
    };
    let rig = song();
    let config = PlayerConfig {
        max_open_files: cap.parse().unwrap(),
        ..config()
    };
    let (mut player, mut audio) = rig.open(config);
    let (from, to) = player.extent();
    let out = render(&mut player, &mut audio, from, to, 512);
    assert!(
        player.problems().is_empty(),
        "{:?}",
        &player.problems()[..1]
    );
    assert_same(&out, &Reference::new(&rig).play(from, out[0].len()), "many");
    let peak = player.peak_open_files();
    assert!(peak > 16 && peak <= config.max_open_files, "{peak}");
    println!("child played {CLIPS} clips");
}

#[test]
fn a_thousand_clips_play_under_low_file_limits() {
    // The default cap under the macOS soft limit, a tighter pair, and a cap
    // the process cannot reach.
    let default = PlayerConfig::default().max_open_files;
    for (limit, cap) in [(256, default), (64, 32), (64, default)] {
        let exe = std::env::current_exe().unwrap();
        let output = Command::new("sh")
            .args(["-c", &format!("ulimit -n {limit} && exec \"$0\" \"$@\"")])
            .arg(exe)
            .args(["--exact", "many_clips_child", "--ignored", "--nocapture"])
            .env(CHILD, cap.to_string())
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && out.contains("child played"),
            "limit {limit}, cap {cap}:\n{out}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
