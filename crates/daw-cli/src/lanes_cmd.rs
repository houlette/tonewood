//! `daw-cli project lanes`: the lanes of a song's parts, which voice each one
//! is, and where it is between left and right.

use std::path::PathBuf;
use std::time::Duration;

use tonewood_project::{inspect, Id, Op, Project, ProjectError, Song, Voice};

use crate::effects_cmd::find_owner;

const WAIT: Duration = Duration::from_secs(60);

fn place(pan: i32) -> String {
    let percent = f64::from(pan.abs()) / 10.0;
    match pan {
        0 => "middle".to_string(),
        p if p < 0 => format!("{percent}% left"),
        _ => format!("{percent}% right"),
    }
}

/// Every lane of the song; false if there is none.
pub fn print_lanes(song: &Song) -> bool {
    let mut any = false;
    for part in song.parts.iter().filter(|p| !p.lanes.is_empty()) {
        any = true;
        println!("  Lanes of {}:", part.name);
        for (lane, (_, pan)) in part.lanes.iter().zip(part.lane_pans()) {
            let voice = match lane.known_voice() {
                None => String::new(),
                Some(Ok(voice)) => format!(", {}", voice.name()),
                Some(Err(name)) => format!(", {name:?}, which this version does not have"),
            };
            let by_hand = if lane.pan.is_some() { " (by hand)" } else { "" };
            let over = if lane.turned_over {
                ", turned over"
            } else {
                ""
            };
            let shift = match lane.shift_frames {
                0 => String::new(),
                n if n > 0 => format!(", {n} frames later"),
                n => format!(", {} frames earlier", -n),
            };
            println!(
                "    {} (id {}){voice}: {}{by_hand}, blend {}%{over}{shift}",
                lane.name,
                lane.id,
                place(pan),
                f64::from(lane.blend) / 10.0
            );
        }
    }
    any
}

/// The outer `None` for a flag that was not given.
#[derive(Default)]
struct Args {
    part: Option<String>,
    name: Option<String>,
    id: Option<Id>,
    voice: Option<Option<Voice>>,
    pan: Option<Option<i32>>,
    blend: Option<i32>,
    turned_over: Option<bool>,
    shift: Option<i32>,
}

impl Args {
    fn set(&self, lane: Id) -> Vec<Op> {
        let voice = self.voice.map(|voice| Op::SetLaneVoice { lane, voice });
        let pan = self.pan.map(|pan| Op::SetLanePan { lane, pan });
        let blend = self.blend.map(|blend| Op::SetBlend { lane, blend });
        let over = self
            .turned_over
            .map(|turned_over| Op::SetLaneTurnedOver { lane, turned_over });
        let shift = self.shift.map(|frames| Op::SetLaneShift { lane, frames });
        [voice, pan, blend, over, shift]
            .into_iter()
            .flatten()
            .collect()
    }
}

pub fn run_lanes_cmd(mut args: impl Iterator<Item = String>) -> Result<(), String> {
    let path = args.next().filter(|p| !p.starts_with('-'));
    let path = PathBuf::from(path.ok_or("missing the path of a .songproj")?);
    let failed = |e: ProjectError| format!("{}: {e}", path.display());
    let Some(action) = args.next() else {
        if !print_lanes(&inspect(&path).map_err(failed)?.document.song) {
            println!("  No lanes");
        }
        return Ok(());
    };
    let add = match action.as_str() {
        "add" => true,
        "set" => false,
        _ => return Err("lanes needs add or set".to_string()),
    };
    let mut given = Args::default();
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("missing value for {flag}"));
        let bad = |_| format!("{flag} takes a whole number");
        match flag.as_str() {
            "--part" if add => given.part = Some(value()?),
            "--name" if add => given.name = Some(value()?),
            "--id" if !add => given.id = Some(value()?.parse().map_err(bad)?),
            "--voice" => {
                let name = value()?;
                let voice = Voice::from_name(&name);
                if voice.is_none() && name != "none" {
                    let names = Voice::ALL.map(Voice::name).join(", ");
                    return Err(format!("no voice {name:?}; there are {names}, or none"));
                }
                given.voice = Some(voice);
            }
            "--pan" => {
                let pan = value()?;
                given.pan = Some(match pan.as_str() {
                    "auto" => None,
                    pan => Some(pan.parse().map_err(bad)?),
                });
            }
            "--turned-over" => {
                given.turned_over = Some(match value()?.as_str() {
                    "yes" => true,
                    "no" => false,
                    _ => return Err("--turned-over takes yes or no".to_string()),
                });
            }
            "--shift" => given.shift = Some(value()?.parse().map_err(bad)?),
            "--blend" => given.blend = Some(value()?.parse().map_err(bad)?),
            _ => return Err(format!("unexpected argument '{flag}'")),
        }
    }

    let mut project = Project::open(&path).map_err(failed)?;
    let (label, ops) = if add {
        let part = given.part.as_deref().ok_or("missing --part")?;
        let part = find_owner(project.song(), part, None)?;
        let name = given.name.clone().ok_or("missing --name")?;
        // One step to undo: the new lane takes the next id.
        let lane = project.document().next_id;
        let mut ops = vec![Op::AddLane { part, name }];
        ops.extend(given.set(lane));
        ("Lane added", ops)
    } else {
        ("Lane set", given.set(given.id.ok_or("missing --id")?))
    };
    if ops.is_empty() {
        return Err("nothing to set".to_string());
    }
    project.apply(label, &ops).map_err(failed)?;
    print_lanes(project.song());
    project.close(WAIT).map_err(failed)
}
