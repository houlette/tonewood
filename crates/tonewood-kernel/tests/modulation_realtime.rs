//! The chorus, phaser and tremolo can run, and be changed, on the audio
//! thread: nothing allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{
    ModKind, ModRate, Modulation, ModulationSettings, NoteFeel, NoteLength, SampleRate,
};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn modulation_and_changing_settings_do_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.3).sin() * 0.9).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    let kinds = [ModKind::Chorus, ModKind::Phaser, ModKind::Tremolo];
    let settings = ModulationSettings::of(ModKind::Chorus);
    let mut effect = Modulation::new(SampleRate::Hz48000, settings, 120.0);
    assert_zero_allocations("modulation", || {
        for round in 0..300 {
            effect.set(ModulationSettings {
                on: round % 47 < 43,
                kind: kinds[round / 25 % 3],
                rate: if round % 40 < 20 {
                    ModRate::Hz(0.1 + round as f64 / 30.0)
                } else {
                    ModRate::Note(NoteLength::Sixteenth, NoteFeel::Triplet)
                },
                depth: (round % 8) as f64 / 7.0,
                width: (round % 5) as f64 / 4.0,
                feedback: (round % 10) as f64 / 10.0,
                shape: (round % 6) as f64 / 5.0,
                blend: (round % 10) as f64 / 9.0,
            });
            effect.set_bpm(60.0 + round as f64);
            if round % 30 == 29 {
                effect.set_beat(round as f64 * 0.77);
            }
            left.copy_from_slice(&audio);
            right.copy_from_slice(&audio);
            effect.process(&mut left, &mut right);
        }
        std::hint::black_box((effect.settings(), &left, &right));
        effect.reset();
    });
}
