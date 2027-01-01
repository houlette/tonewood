//! Seeded random edit sequences: undo-all returns to the exact start and
//! redo-all to the exact end, also across reopening.

mod common;

use common::*;
use tonewood_dsp::{ClearBand, StudioRoom};
use tonewood_project::model::{ControlChange, CurvePoint, Note, SignatureChange, TempoPoint};
use tonewood_project::{
    EffectKind, Id, InstrumentKind, Op, Options, Position, Project, ProjectError, Song, Target,
    Voice, PPQ,
};

fn random_op(rng: &mut Rng, song: &Song) -> Option<Op> {
    let ids = |v: Vec<Id>, rng: &mut Rng| rng.pick(&v);
    let arrangement = ids(song.arrangements.iter().map(|x| x.id).collect(), rng)?;
    let part = ids(song.parts.iter().map(|x| x.id).collect(), rng)?;
    let order = &song.arrangement(arrangement)?.order;
    let listed = rng.pick(order);
    let any_section = ids(song.sections.iter().map(|x| x.id).collect(), rng);
    let take = ids(song.takes.iter().map(|x| x.id).collect(), rng);
    let clip = ids(song.clips.iter().map(|x| x.id).collect(), rng);
    let note_clip = ids(song.note_clips.iter().map(|x| x.id).collect(), rng);
    let line = ids(song.lines.iter().map(|x| x.id).collect(), rng);
    let lane = ids(
        song.parts
            .iter()
            .flat_map(|p| &p.lanes)
            .map(|x| x.id)
            .collect(),
        rng,
    );
    let snap = ids(song.mix_snapshots.iter().map(|x| x.id).collect(), rng);
    let chains = song.effect_chains().flat_map(|(_, chain)| chain);
    let effect = ids(chains.map(|e| e.id).collect(), rng);
    let n = rng.below(1000) as i32;
    let tick = rng.below(16) as i64 * PPQ;
    let target = Target::new(rng.pick(&[Some(part), lane, None]).flatten(), "level");
    let at = match any_section {
        Some(s) if rng.below(4) > 0 => Position::in_section(s, tick),
        _ => Position::in_song(tick),
    };
    Some(match rng.below(64) {
        63 => Op::SplitNoteClip {
            note_clip: note_clip?,
            tick: 1 + i64::from(n),
            at,
        },
        57 => Op::SplitClip {
            clip: clip?,
            length_frames: n as u64,
            at,
            source_offset_frames: song
                .clips
                .iter()
                .find(|c| Some(c.id) == clip)?
                .source_offset_frames
                + n as u64 / 2,
            fade_frames: n as u64 / 4,
        },
        58 => Op::SetTakeHome {
            take: take?,
            part,
            at,
            source_offset_frames: 0,
            length_frames: n as u64,
        },
        36 => Op::SetSectionTempo {
            section: any_section?,
            points: (0..rng.below(3))
                .map(|i| {
                    TempoPoint::new(i as i64 * PPQ, 60_000 + n as u32, (n % 2 == 0).then_some(n))
                })
                .collect(),
        },
        37 => Op::SetSectionSignatures {
            section: any_section?,
            changes: (n % 3 > 0)
                .then(|| SignatureChange::new(4 * PPQ * (1 + i64::from(n % 3)), 2, 4))
                .into_iter()
                .collect(),
        },
        38 => Op::SetSectionLength {
            section: any_section?,
            length_ticks: (1 + rng.below(32)) as i64 * PPQ,
        },
        0 => Op::SetTitle(format!("song {n}")),
        1 => Op::SetTempo {
            milli_bpm: 60_000 + n as u32,
        },
        2 => Op::AddSection {
            arrangement,
            index: rng.below(order.len() + 1),
            name: format!("S{n}"),
            length_ticks: 4 * PPQ,
            time_signature: (n % 3 == 0).then_some((2, 4)),
        },
        3 => Op::MoveSection {
            arrangement,
            section: listed?,
            to_index: rng.below(order.len()),
        },
        4 if song.sections.len() < 12 => Op::DuplicateSection {
            arrangement,
            section: listed?,
        },
        5 => Op::DeleteSection {
            arrangement,
            section: listed?,
        },
        6 if song.arrangements.len() < 3 => Op::AddArrangement {
            name: format!("A{n}"),
            copy_of: arrangement,
        },
        7 => Op::DeleteArrangement { arrangement },
        8 => Op::SetActiveArrangement { arrangement },
        9 => Op::PlaceSection {
            arrangement,
            section: any_section?,
            index: rng.below(order.len() + 1),
        },
        10 => Op::AddPart {
            name: format!("P{n}"),
        },
        11 => Op::RemovePart { part },
        12 => Op::SetLevel { part, centi_db: -n },
        13 => Op::SetMute {
            part,
            mute: n % 2 == 0,
        },
        14 => Op::SetBadges {
            part,
            tuning: (n % 2 == 0).then(|| "DADGAD".into()),
            capo: Some((n % 12) as u8),
            pickup: None,
            mic: None,
        },
        15 => Op::AddLane {
            part,
            name: format!("L{n}"),
        },
        16 => Op::SetBlend {
            lane: lane?,
            blend: n,
        },
        17 => Op::RemoveLane { lane: lane? },
        59 => Op::SetLaneVoice {
            lane: lane?,
            voice: rng.pick(&Voice::ALL).filter(|_| n % 4 > 0),
        },
        60 => Op::SetLanePan {
            lane: lane?,
            pan: (n % 4 > 0).then_some(n - 500),
        },
        61 => Op::SetLaneTurnedOver {
            lane: lane?,
            turned_over: n % 2 == 0,
        },
        62 => Op::SetLaneShift {
            lane: lane?,
            frames: n - 500,
        },
        18 | 19 => Op::AddClip {
            part,
            lane: None,
            take: take?,
            at,
            source_offset_frames: n as u64,
            length_frames: 1000,
        },
        20 => Op::MoveClip {
            clip: clip?,
            part,
            lane: None,
            at,
        },
        21 => Op::SetClipGain {
            clip: clip?,
            centi_db: -n,
        },
        22 => Op::SetClipFades {
            clip: clip?,
            fade_in_frames: n as u64 / 4,
            fade_out_frames: 1,
        },
        23 => Op::RemoveClip { clip: clip? },
        24 => Op::AddLine {
            kind: "lyric".into(),
            at,
            text: format!("line {n}"),
        },
        25 => Op::SetLine {
            line: line?,
            at,
            text: format!("words {n}"),
        },
        26 => Op::RemoveLine { line: line? },
        27 => Op::AddSnapshot {
            name: format!("M{n}"),
            values: Vec::new(),
        },
        28 => Op::RemoveSnapshot { snapshot: snap? },
        29 => Op::AssignSnapshot {
            arrangement,
            section: listed?,
            snapshot: rng.pick(&[snap, None]).flatten(),
        },
        30 => Op::SetAdjustment {
            arrangement,
            section: listed?,
            target,
            value: (n % 4 > 0).then_some(i64::from(n)),
        },
        31 => Op::SetCurve {
            arrangement,
            section: listed,
            target,
            points: (0..rng.below(3))
                .map(|i| CurvePoint {
                    tick: i as i64 * PPQ,
                    value: i64::from(n),
                    extra: Default::default(),
                })
                .collect(),
        },
        32 => Op::SetPan { part, pan: n - 500 },
        33 => Op::RenameSection {
            section: any_section?,
            name: format!("R{n}"),
        },
        34 => Op::RemoveTake { take: take? },
        39 => Op::SetStudioRoom(StudioRoom::ALL[n as usize % 3]),
        40 => Op::SetDistance { part, distance: n },
        41 | 42 => Op::SetMakeRoom {
            part,
            key: rng
                .pick(&[lane, song.parts.first().map(|p| p.id)])
                .flatten()?,
            band: ClearBand::ALL[n as usize % 2],
            amount: (n % 5 > 0).then_some(n * 3 / 5),
        },
        43 | 44 => Op::AddEffect {
            owner: rng
                .pick(&[lane, song.parts.first().map(|p| p.id)])
                .flatten()?,
            index: (n % 2 == 0).then_some(n as usize % 3),
            kind: EffectKind::ALL[n as usize % EffectKind::ALL.len()],
            settings: Default::default(),
        },
        45 => Op::SetEffect {
            effect: effect?,
            band: (n % 2 == 0).then_some(n as usize % 3),
            settings: [("threshold_centi_db".to_string(), (-n).into())].into(),
        },
        46 => Op::MoveEffect {
            effect: effect?,
            to_index: n as usize % 3,
        },
        47 => Op::RemoveEffect { effect: effect? },
        48 => Op::SetEffectBlend {
            effect: effect?,
            blend: n,
        },
        49 | 50 => Op::SetInstrument {
            owner: lane.filter(|_| n % 2 == 0).unwrap_or(part),
            kind: InstrumentKind::ALL[n as usize % 4],
            preset: None,
            settings: Default::default(),
        },
        51 => Op::ChangeInstrument {
            owner: lane.filter(|_| n % 2 == 0).unwrap_or(part),
            settings: [("level_centi_db".to_string(), (-n).into())].into(),
        },
        52 => Op::RemoveInstrument { owner: part },
        53 | 54 => Op::AddNoteClip {
            part,
            lane: lane.filter(|_| n % 3 == 0),
            at,
            length_ticks: 4 * PPQ,
            notes: (0..n % 4)
                .map(|i| Note::new(i64::from(i) * 240, 200, 60 + i as u8, 1 + (n % 127) as u8))
                .collect(),
            controls: vec![ControlChange::new(0, 64, (n % 128) as u8)],
        },
        55 => match note_clip? {
            note_clip if n % 2 == 0 => Op::MoveNoteClip {
                note_clip,
                part,
                lane: None,
                at,
            },
            note_clip => Op::SetNoteClip {
                note_clip,
                length_ticks: 1 + i64::from(n),
                notes: vec![Note::new(0, 1, 60, 90)],
                controls: Vec::new(),
            },
        },
        56 => Op::RemoveNoteClip {
            note_clip: note_clip?,
        },
        _ => Op::SetKey {
            tonic: "D".into(),
            mode: "dorian".into(),
        },
    })
}

/// One random edit, drag, undo or redo. Refused edits change nothing.
fn random_edit(rng: &mut Rng, p: &mut Project) {
    match rng.below(12) {
        0 => {
            p.undo().expect("undo");
        }
        1 => {
            p.redo().expect("redo");
        }
        2 => p.end_drag(),
        choice => {
            let ops: Vec<Op> = (0..1 + rng.below(3))
                .filter_map(|_| random_op(rng, p.song()))
                .collect();
            let before = p.document().clone();
            let result = if choice < 5 {
                p.drag("g", "dragged", &ops)
            } else {
                p.apply("edited", &ops)
            };
            match result {
                Ok(_) => {}
                Err(ProjectError::Invalid(_)) => assert_eq!(p.document(), &before),
                Err(e) => panic!("{e}"),
            }
        }
    }
}

#[test]
fn undo_all_and_redo_all_are_exact_across_reopening() {
    for seed in 1..=8_u64 {
        let t = Temp::new("random");
        let options = Options {
            history_limit: 10_000,
            // Small, so automatic checkpoints happen along the way.
            checkpoint_records: 37,
            hook: None,
        };
        let mut p = Project::create_with(t.song(), "x", options.clone()).expect("create");
        fill(&mut p, &t.0);
        let start = p.song().clone();
        let base_steps = p.undo_steps();
        let mut rng = Rng(seed);
        for i in 0..400 {
            random_edit(&mut rng, &mut p);
            if i % 90 == 89 {
                let (song, steps) = (p.song().clone(), (p.undo_steps(), p.redo_steps()));
                drop(p);
                p = Project::open_with(t.song(), options.clone()).expect("reopen");
                assert_eq!(p.song(), &song, "seed {seed} edit {i}");
                assert_eq!((p.undo_steps(), p.redo_steps()), steps);
                assert!(p.report().problems.is_empty(), "{:?}", p.report());
            }
        }
        while p.redo().expect("redo").is_some() {}
        let end = p.song().clone();
        let steps = p.undo_steps() - base_steps;
        assert!(steps > 50, "seed {seed}: only {steps} steps");
        for _ in 0..steps {
            p.undo().expect("undo").expect("step");
        }
        assert_eq!(p.song(), &start, "seed {seed}: undo all");
        p.flush(WAIT).expect("saved");

        // Half of the redos from the journal alone, half after a checkpoint.
        for _ in 0..steps / 2 {
            p.redo().expect("redo").expect("step");
        }
        let middle = p.song().clone();
        p.flush(WAIT).expect("saved");
        let crashed = t.0.join("Crashed.songproj");
        copy_tree(&t.song(), &crashed);
        let recovered = Project::open_with(&crashed, options.clone()).expect("recover");
        assert_eq!(recovered.song(), &middle, "seed {seed}: recovered");
        assert!(
            recovered.report().problems.is_empty(),
            "{:?}",
            recovered.report()
        );
        drop(recovered);
        drop(p);
        let mut p = Project::open_with(t.song(), options).expect("reopen");
        while p.redo().expect("redo").is_some() {}
        assert_eq!(p.song(), &end, "seed {seed}: redo all");
    }
}
