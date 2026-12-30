//! The audio thread's half does not allocate, whatever the notes do and while
//! the disk's half works on a thread of its own (RTSan checks the rest when
//! enabled).

mod common;

use std::time::Duration;

use common::*;
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};
use tonewood_sampler::SamplerEvent;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn playing_does_not_allocate_and_the_disk_keeps_up() {
    let folder = Folder::new();
    let mut sfz = String::from(
        "<global> ampeg_release=0.05 volume_oncc1=-6 pan_oncc1=50 xfin_hicc2=1 rt_decay=6
         <control> set_cc2=1\n",
    );
    for i in 0..12 {
        let mut wav = Wav::new(noise(200_000));
        (wav.bits, wav.channels) = (16, 1 + i % 2);
        folder.wav(&format!("{i}.wav"), &wav);
        let key = 24 + 8 * i;
        sfz += &format!(
            "<group> sample={i}.wav lokey={key} hikey={} pitch_keycenter={key} group={i}
             <region> off_by={i} hirand=0.5 loop_mode=loop_sustain loop_start=20000 loop_end=60000
             <region> lorand=0.5 seq_length=2
             <region> trigger=release offset=100 <region> on_locc4=64 key=-1\n",
            key + 7
        );
    }
    let instrument = folder.load(&sfz).unwrap();
    assert_eq!(instrument.report().problem_count, 0);
    let (mut sampler, streamer) = make(&instrument, 24);
    let stats = sampler.stats();
    let disk = streamer.spawn().expect("thread");

    let events: Vec<Vec<SamplerEvent>> = (0..750_usize)
        .map(|block| {
            let key = 24 + (block * 37 % 96) as u8;
            let mut messages = Vec::new();
            match block % 10 {
                0 => messages.push(on(key, 1 + (block % 127) as u8)),
                1 => messages.extend([cc(1, (block % 128) as u8), bend((block * 21) as u16)]),
                3 => messages.push(cc(64, if block % 30 < 10 { 127 } else { 0 })),
                5 => messages.push(cc(4, (block % 100) as u8)),
                7 => messages.push(off(24 + ((block - 7) * 37 % 96) as u8)),
                _ => {}
            }
            let place = |message| SamplerEvent {
                offset: (block % 128) as u32,
                message,
            };
            messages.into_iter().map(place).collect()
        })
        .collect();

    // Two seconds, at no more than the speed of sound: if the machine is busy,
    // the disk's half gets that time too.
    let mut peak = 0.0_f32;
    for events in &events {
        std::thread::sleep(Duration::from_secs_f64(128.0 / 48_000.0));
        let (mut left, mut right) = ([0.0; 128], [0.0; 128]);
        assert_zero_allocations("sampler", || {
            sampler.process(&mut left, &mut right, events);
        });
        peak = left.iter().chain(&right).fold(peak, |p, x| p.max(x.abs()));
    }
    drop(disk);
    let stats = stats.read();
    assert!(peak > 0.1 && peak.is_finite());
    assert!(stats.stolen > 0 && stats.frames_read > 100_000, "{stats:?}");
    assert_eq!(
        (stats.missed_frames, stats.disk_errors),
        (0, 0),
        "{stats:?}"
    );
}
