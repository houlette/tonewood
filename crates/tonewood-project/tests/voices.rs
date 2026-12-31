//! The vocal stack: where each voice goes by itself, who steps back for whom,
//! and how both are stored.

mod common;

use std::fs;

use common::*;
use serde_json::{json, Value};
use tonewood_project::{Id, Op, Project, Voice};

/// A song whose vocals have one lane per entry.
fn stack(t: &Temp, voices: &[Option<Voice>]) -> (Project, Vec<Id>) {
    let mut p = Project::create(t.song(), "x").expect("create");
    let part = p.song().parts[0].id;
    let lanes = voices.iter().enumerate().map(|(i, &voice)| {
        // One step to undo: the new lane takes the next id.
        let lane = p.document().next_id;
        let name = format!("Lane {i}");
        let ops = [Op::AddLane { part, name }, Op::SetLaneVoice { lane, voice }];
        assert_eq!(p.apply("Lane", &ops).expect("lane").created, [lane]);
        lane
    });
    let lanes = lanes.collect();
    (p, lanes)
}

fn pans(p: &Project) -> Vec<i32> {
    let pans = p.song().parts[0].lane_pans();
    pans.into_iter().map(|(_, pan)| pan).collect()
}

#[test]
fn each_voice_finds_its_place() {
    use Voice::*;
    let cases: &[(&[Option<Voice>], &[i32])] = &[
        (&[], &[]),
        (&[None, None], &[0, 0]),
        (&[Some(Lead), None], &[0, 0]),
        (&[Some(Lead), Some(Double)], &[0, 0]),
        (&[Some(Double), Some(Lead), Some(Double)], &[-800, 0, 800]),
        (&[Some(Double), Some(Double), Some(Double)], &[-800, 800, 0]),
        (&[Some(High)], &[0]),
        // From the highest down, whatever the order of the lanes.
        (&[Some(Low), Some(High)], &[500, -500]),
        (&[Some(Mid), Some(Low)], &[-500, 500]),
        (&[Some(Mid), Some(Low), Some(High)], &[0, 500, -500]),
        (&[Some(High), Some(High)], &[-500, 500]),
        // A pair of one voice, and one left over.
        (&[Some(High), Some(High), Some(Low)], &[-500, 500, 0]),
        (
            &[
                Some(Lead),
                Some(Double),
                Some(Double),
                Some(High),
                Some(Mid),
                Some(Low),
            ],
            &[0, -800, 800, -500, 0, 500],
        ),
    ];
    for (i, (voices, want)) in cases.iter().enumerate() {
        let t = Temp::new(&format!("voices-{i}"));
        let (p, _) = stack(&t, voices);
        assert_eq!(pans(&p), *want, "{voices:?}");
    }
}

#[test]
fn a_pan_set_by_hand_wins_and_moves_nobody_else() {
    let t = Temp::new("voices-hand");
    let both = [Some(Voice::Double), Some(Voice::Double)];
    let (mut p, lanes) = stack(&t, &both);
    let mut set = |pan| {
        p.apply(
            "Pan",
            &[Op::SetLanePan {
                lane: lanes[0],
                pan,
            }],
        )
    };
    set(Some(1001)).expect_err("too far");
    set(Some(-1001)).expect_err("too far");
    // In the middle by hand is not the same as left to its voice.
    set(Some(0)).expect("middle");
    assert_eq!(pans(&p), [0, 800]);
    p.undo().expect("undo").expect("step");
    assert_eq!(pans(&p), [-800, 800]);
    p.redo().expect("redo").expect("step");
    let back = Op::SetLanePan {
        lane: lanes[0],
        pan: None,
    };
    p.apply("Back", &[back]).expect("back");
    assert_eq!(pans(&p), [-800, 800]);
}

#[test]
fn the_other_doubles_and_harmonies_step_back_but_not_the_lead() {
    use Voice::*;
    let t = Temp::new("voices-back");
    let voices = [Some(Lead), Some(Double), Some(High), Some(Low), None];
    let (p, l) = stack(&t, &voices);
    let part = &p.song().parts[0];
    assert_eq!(part.stepping_back_for(l[2]), [l[1], l[3]]);
    assert_eq!(part.stepping_back_for(l[1]), [l[2], l[3]]);
    for lane in [l[0], l[4], part.id, 999] {
        assert!(part.stepping_back_for(lane).is_empty(), "{lane}");
    }
    assert!(p.song().parts[1].stepping_back_for(l[2]).is_empty());
}

#[test]
fn voices_are_stored_by_name_and_unknown_ones_are_kept() {
    let t = Temp::new("voices-stored");
    let (mut p, lanes) = stack(&t, &[Some(Voice::High), None]);
    let lane = lanes[1];
    p.apply(
        "Pan",
        &[Op::SetLanePan {
            lane,
            pan: Some(-250),
        }],
    )
    .expect("pan");
    p.close(WAIT).expect("close");
    let path = t.song().join("project.json");
    let read =
        || -> Value { serde_json::from_slice(&fs::read(&path).expect("read")).expect("json") };
    let mut json = read();
    let stored = &mut json["song"]["parts"][0]["lanes"];
    assert_eq!(stored[0]["voice"], json!("high"));
    assert!(stored[0].get("pan").is_none() && stored[1].get("voice").is_none());
    assert_eq!(stored[1]["pan"], json!(-250));

    stored[0]["voice"] = json!("whistle");
    fs::remove_dir_all(t.song().join("journal")).expect("journal");
    fs::write(&path, json.to_string()).expect("write");
    let mut p = Project::open(t.song()).expect("open");
    let part = &p.song().parts[0];
    assert_eq!(part.lanes[0].known_voice(), Some(Err("whistle")));
    assert_eq!(pans(&p), [0, -250]);
    p.apply("Title", &[Op::SetTitle("y".into())])
        .expect("title");
    p.close(WAIT).expect("close");
    let kept = &read()["song"]["parts"][0]["lanes"][0]["voice"];
    assert_eq!(*kept, json!("whistle"));
}

#[test]
fn how_a_lane_is_lined_up_is_stored_only_if_it_is() {
    let t = Temp::new("lanes-lined-up");
    let (mut p, lanes) = stack(&t, &[None, None]);
    let lane = lanes[1];
    let shift = |frames| Op::SetLaneShift { lane, frames };
    p.apply("Shift", &[shift(9601)]).expect_err("too far");
    p.apply("Shift", &[shift(-9601)]).expect_err("too far");
    let turned_over = true;
    let ops = [Op::SetLaneTurnedOver { lane, turned_over }, shift(-44)];
    p.apply("Line up", &ops).expect("line up");
    p.close(WAIT).expect("close");
    let file = fs::read(t.song().join("project.json")).expect("read");
    let json: Value = serde_json::from_slice(&file).expect("json");
    let stored = &json["song"]["parts"][0]["lanes"];
    assert!(stored[0].get("turned_over").is_none() && stored[0].get("shift_frames").is_none());
    assert_eq!(stored[1]["turned_over"], json!(true));
    assert_eq!(stored[1]["shift_frames"], json!(-44));
    let mut p = Project::open(t.song()).expect("open");
    let lined_up = |p: &Project| {
        let lane = &p.song().parts[0].lanes[1];
        (lane.turned_over, lane.shift_frames)
    };
    assert_eq!(lined_up(&p), (true, -44));
    p.undo().expect("undo");
    assert_eq!(lined_up(&p), (false, 0));
}

#[test]
fn the_app_sends_them_as_json() {
    let op = |json: Value| serde_json::from_value::<Op>(json);
    let set = |voice| Op::SetLaneVoice { lane: 9, voice };
    let json = json!({"set_lane_voice": {"lane": 9, "voice": "low"}});
    assert_eq!(op(json).expect("low"), set(Some(Voice::Low)));
    let json = json!({"set_lane_voice": {"lane": 9, "voice": null}});
    assert_eq!(op(json).expect("none"), set(None));
    op(json!({"set_lane_voice": {"lane": 9, "voice": "whistle"}})).expect_err("unknown");
    // Left out it is a mistake, not "none".
    op(json!({"set_lane_voice": {"lane": 9}})).expect_err("missing");
    let json = json!({"set_lane_turned_over": {"lane": 9, "turned_over": true}});
    let turned_over = true;
    assert_eq!(
        op(json).expect("over"),
        Op::SetLaneTurnedOver {
            lane: 9,
            turned_over
        }
    );
    let json = json!({"set_lane_shift": {"lane": 9, "frames": -44}});
    let frames = -44;
    assert_eq!(
        op(json).expect("shift"),
        Op::SetLaneShift { lane: 9, frames }
    );
    let json = json!({"set_lane_pan": {"lane": 9, "pan": null}});
    assert_eq!(
        op(json).expect("pan"),
        Op::SetLanePan { lane: 9, pan: None }
    );
}
