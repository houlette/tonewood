//! Effects in the song: editing, limits, undo, and what a newer version adds.

mod common;

use std::fs;

use common::*;
use serde_json::{json, Value};
use tonewood_project::effects::{Range, Settings, MAX_EFFECTS};
use tonewood_project::model::Effect;
use tonewood_project::{EffectKind, Id, Op, Project};

fn set(pairs: &[(&str, Value)]) -> Settings {
    let pairs = pairs.iter();
    pairs.map(|(k, v)| (k.to_string(), v.clone())).collect()
}

fn add(owner: Id, kind: EffectKind, settings: Settings) -> Op {
    Op::AddEffect {
        owner,
        index: None,
        kind,
        settings,
    }
}

fn change(effect: Id, band: Option<usize>, settings: Settings) -> Op {
    Op::SetEffect {
        effect,
        band,
        settings,
    }
}

fn read(t: &Temp) -> Value {
    let bytes = fs::read(t.song().join("project.json")).expect("read");
    serde_json::from_slice(&bytes).expect("json")
}

#[test]
fn a_song_without_effects_does_not_mention_them() {
    let t = Temp::new("fx-none");
    let mut p = Project::create(t.song(), "x").expect("create");
    fill(&mut p, &t.0);
    let vocals = p.song().parts[0].id;
    let before = p.song().clone();
    let fx = one(&mut p, add(vocals, EffectKind::Eq, set(&[])));
    p.apply("Remove", &[Op::RemoveEffect { effect: fx }])
        .expect("remove");
    assert_eq!(p.song(), &before);
    p.close(WAIT).expect("close");
    let text = fs::read_to_string(t.song().join("project.json")).expect("read");
    assert!(!text.contains("effects"), "{text}");
    assert!(text.contains("\"format_version\": 1"));
}

#[test]
fn a_chain_is_edited_saved_and_undone() {
    let t = Temp::new("fx-chain");
    let mut p = Project::create(t.song(), "x").expect("create");
    let ids = fill(&mut p, &t.0);
    let start = p.song().clone();
    let steps = p.undo_steps();
    let comp = one(
        &mut p,
        add(
            ids.lead,
            EffectKind::Compressor,
            set(&[("character", json!("opto"))]),
        ),
    );
    let eq = one(
        &mut p,
        Op::AddEffect {
            owner: ids.lead,
            index: Some(0),
            kind: EffectKind::Eq,
            settings: set(&[]),
        },
    );
    let glue = one(&mut p, add(ids.vocals, EffectKind::Saturation, set(&[])));
    let cut = set(&[
        ("shape", json!("low_cut")),
        ("slope_db_per_octave", json!(24)),
    ]);
    p.apply("Band", &[change(eq, Some(0), cut)]).expect("band");
    p.apply(
        "More",
        &[
            Op::SetEffectBlend {
                effect: comp,
                blend: 600,
            },
            Op::SetEffectBypass {
                effect: glue,
                bypass: true,
            },
            Op::MoveEffect {
                effect: comp,
                to_index: 0,
            },
            change(comp, None, set(&[("ratio", json!(8000))])),
        ],
    )
    .expect("more");

    let end = p.song().clone();
    let order = |p: &Project| -> Vec<Id> {
        let lead = &p.song().parts[0].lanes[0];
        lead.effects.iter().map(|e| e.id).collect()
    };
    assert_eq!(order(&p), [comp, eq]);
    // Everything is written out, so a later default cannot change the song.
    let e = p.song().effect(comp).expect("compressor");
    let all = EffectKind::Compressor.params();
    assert_eq!(e.settings.len(), all.len());
    assert_eq!(e.settings["character"], "opto");
    assert_eq!(e.settings["attack_us"], 10_000, "as an opto starts");
    assert_eq!(e.settings["ratio"], 8000);
    let band = &p.song().effect(eq).expect("eq").bands[0];
    assert_eq!(
        (&band["on"], &band["shape"]),
        (&json!(true), &json!("low_cut"))
    );

    p.close(WAIT).expect("close");
    let mut p = Project::open(t.song()).expect("open");
    assert_eq!(p.song(), &end);
    for _ in steps..p.undo_steps() {
        p.undo().expect("undo").expect("step");
    }
    assert_eq!(p.song(), &start);
    while p.redo().expect("redo").is_some() {}
    assert_eq!(p.song(), &end);
    // They go with their lane.
    p.apply(
        "Lane",
        &[
            Op::MoveClip {
                clip: ids.clip,
                part: ids.vocals,
                lane: None,
                at: Default::default(),
            },
            Op::RemoveLane { lane: ids.lead },
        ],
    )
    .expect("lane");
    assert!(p.song().effect(comp).is_none());
    assert!(p.song().effect(glue).is_some());
}

#[test]
fn what_makes_no_sense_is_refused() {
    let t = Temp::new("fx-bad");
    let mut p = Project::create(t.song(), "x").expect("create");
    let vocals = p.song().parts[0].id;
    let comp = one(&mut p, add(vocals, EffectKind::Compressor, set(&[])));
    let eq = one(&mut p, add(vocals, EffectKind::Eq, set(&[])));
    let before = p.document().clone();
    let bad = |settings| change(comp, None, settings);
    for op in [
        add(999, EffectKind::Eq, set(&[])),
        add(vocals, EffectKind::Eq, set(&[("q", json!(700))])),
        add(vocals, EffectKind::Delay, set(&[("nope", json!(1))])),
        bad(set(&[("ratio", json!(4.0))])),
        bad(set(&[("ratio", json!("4"))])),
        bad(set(&[("ratio", json!(999))])),
        bad(set(&[("ratio", json!(100_001))])),
        bad(set(&[("character", json!("tube"))])),
        bad(set(&[("threshold", json!(-1000))])),
        change(comp, Some(0), set(&[("ratio", json!(4000))])),
        change(eq, None, set(&[("q", json!(700))])),
        change(eq, Some(1), set(&[("q", json!(700))])),
        change(eq, Some(12), set(&[("q", json!(700))])),
        change(999, None, set(&[])),
        Op::SetEffectBlend {
            effect: comp,
            blend: 1001,
        },
        Op::MoveEffect {
            effect: comp,
            to_index: 2,
        },
        Op::RemoveEffect { effect: vocals },
    ] {
        p.apply("Bad", std::slice::from_ref(&op))
            .expect_err(&format!("{op:?}"));
        assert_eq!(p.document(), &before);
    }
    let more = vec![add(vocals, EffectKind::Eq, set(&[])); MAX_EFFECTS - 2];
    p.apply("Full", &more).expect("sixteen");
    p.apply("Over", &more[..1]).expect_err("seventeen");
}

/// The app sends operations as JSON.
#[test]
fn operations_are_read_from_json() {
    let op: Op = serde_json::from_value(json!({"add_effect": {
        "owner": 1, "kind": "delay", "settings": {"note": "quarter"}
    }}))
    .expect("add");
    let quarter = set(&[("note", json!("quarter"))]);
    assert_eq!(op, add(1, EffectKind::Delay, quarter));
    let unknown = json!({"add_effect": {"owner": 1, "kind": "flanger"}});
    serde_json::from_value::<Op>(unknown).expect_err("no such effect");
}

#[test]
fn what_a_newer_version_wrote_is_kept_named_and_defaulted() {
    let t = Temp::new("fx-newer");
    let mut p = Project::create(t.song(), "x").expect("create");
    let vocals = p.song().parts[0].id;
    one(&mut p, add(vocals, EffectKind::Compressor, set(&[])));
    p.close(WAIT).expect("close");
    let mut song = read(&t);
    let effects = &mut song["song"]["parts"][0]["effects"];
    effects[0]["settings"]["character"] = json!("vari_mu");
    effects[0]["settings"]["mix_law"] = json!([1, 2.5]);
    effects[0]["settings"]
        .as_object_mut()
        .expect("settings")
        .remove("ratio");
    let shimmer = json!({
        "id": 900, "kind": "shimmer", "blend": 100, "bypass": true,
        "settings": {"ratio": -1.5}, "bands": [{"on": "maybe"}], "seed": 7
    });
    effects.as_array_mut().expect("list").push(shimmer);
    let kept = effects.clone();
    fs::remove_dir_all(t.song().join("journal")).expect("journal");
    fs::write(t.song().join("project.json"), song.to_string()).expect("write");

    let mut p = Project::open(t.song()).expect("open");
    let [comp, shimmer] = &p.song().parts[0].effects[..] else {
        panic!("two effects");
    };
    assert_eq!(
        comp.unknown_settings(),
        ["character = \"vari_mu\"", "mix_law"]
    );
    let values = comp.values().expect("known");
    assert_eq!((values[0], values[2]), (0, 4000), "the defaults");
    assert_eq!(shimmer.known_kind(), Err("shimmer"));
    assert_eq!(shimmer.values(), None);
    let id = shimmer.id;
    p.apply("Set", &[change(id, None, set(&[("ratio", json!(1))]))])
        .expect_err("not known");
    p.apply(
        "Move there and back",
        &[
            Op::MoveEffect {
                effect: id,
                to_index: 0,
            },
            Op::MoveEffect {
                effect: id,
                to_index: 1,
            },
            Op::SetTitle("y".into()),
        ],
    )
    .expect("move");
    // No id is handed out again.
    assert!(one(&mut p, add(vocals, EffectKind::Eq, set(&[]))) > 900);
    p.undo().expect("undo").expect("eq");
    p.close(WAIT).expect("close");
    assert_eq!(read(&t)["song"]["parts"][0]["effects"], kept);
}

#[test]
fn values_follow_the_tables() {
    for kind in EffectKind::ALL {
        let params = kind.params();
        let mut e = Effect {
            id: 1,
            kind: kind.name().into(),
            bypass: false,
            blend: 1000,
            settings: set(&[]),
            bands: Vec::new(),
            extra: Default::default(),
        };
        let defaults = e.values().expect("known");
        for (i, param) in params.iter().enumerate() {
            let (value, want) = match param.range {
                Range::Number(low, high, now) => {
                    let n = if now == low { high } else { low };
                    (json!(n), n)
                }
                Range::Choice(names, now) => {
                    let n = (now as usize + 1) % names.len();
                    (json!(names[n]), n as i32)
                }
                Range::Switch(now) => (json!(!now), i32::from(!now)),
                Range::Drawbars(..) | Range::Path => panic!("no effect has {}", param.name),
            };
            let one = set(&[(param.name, value)]);
            let mut want_all = defaults;
            if kind.bands() > 0 {
                e.bands = vec![set(&[]), one];
                want_all[params.len() + i] = want;
            } else {
                e.settings = one;
                want_all[i] = want;
            }
            assert_eq!(e.values(), Some(want_all), "{kind:?} {}", param.name);
            assert!(e.unknown_settings().is_empty());
        }
    }
}
