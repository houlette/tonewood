//! `daw-cli project effects`: the effects of a song's parts and lanes.
//!
//! Settings are given and shown as they are in the song file, in the units of
//! `docs/SONGPROJ_FORMAT.md`.

use std::path::PathBuf;
use std::time::Duration;

use tonewood_project::effects::{Param, Range, Settings};
use tonewood_project::model::Effect;
use tonewood_project::{inspect, EffectKind, Id, Op, Project, ProjectError, Song};

const WAIT: Duration = Duration::from_secs(60);

pub(crate) fn settings_line(settings: &Settings) -> String {
    let each = settings.iter().map(|(name, value)| match value.as_str() {
        Some(word) => format!("{name}={word}"),
        None => format!("{name}={value}"),
    });
    each.collect::<Vec<_>>().join(" ")
}

fn lines(effect: &Effect) -> Vec<String> {
    let mut first = format!("{} (id {})", effect.kind, effect.id);
    if effect.blend != 1000 {
        first += &format!(", blend {}%", f64::from(effect.blend) / 10.0);
    }
    if effect.bypass {
        first += ", off";
    }
    if effect.known_kind().is_err() {
        first += ", which this version does not have";
    }
    let mut out = vec![first];
    if !effect.settings.is_empty() {
        out.push(format!("  {}", settings_line(&effect.settings)));
    }
    for (i, band) in effect.bands.iter().enumerate() {
        out.push(format!("  band {i}: {}", settings_line(band)));
    }
    out
}

/// Every chain of the song; false if there is none.
pub fn print_effects(song: &Song) -> bool {
    let mut any = false;
    for (owner, chain) in song.effect_chains().filter(|(_, c)| !c.is_empty()) {
        any = true;
        let Some(part) = song.part_of(owner) else {
            continue;
        };
        let lane = part.lanes.iter().find(|l| l.id == owner);
        let lane = lane.map_or(String::new(), |l| format!(", {}", l.name));
        println!("  Effects on {}{lane}:", part.name);
        for (i, effect) in chain.iter().enumerate() {
            let mut lines = lines(effect).into_iter();
            println!("    {i}. {}", lines.next().unwrap_or_default());
            for line in lines {
                println!("       {line}");
            }
        }
    }
    any
}

pub(crate) fn describe(param: &Param) -> String {
    match param.range {
        Range::Number(low, high, start) => format!("{low} to {high}, starts at {start}"),
        Range::Choice(names, start) => {
            let start = names.get(start as usize).unwrap_or(&"");
            format!("{}, starts at {start}", names.join("|"))
        }
        Range::Switch(start) => format!("true|false, starts at {start}"),
        Range::Drawbars(count, start) => {
            format!("{count} drawbars, each 0 to 8, starts at {start:0count$}")
        }
        Range::Path => "a file or folder".to_string(),
    }
}

fn print_kinds() {
    for kind in EffectKind::ALL {
        match kind.bands() {
            0 => println!("{}", kind.name()),
            n => println!("{}, for each of up to {n} bands", kind.name()),
        }
        for param in kind.params() {
            println!("  {:<26} {}", param.name, describe(param));
        }
    }
    println!(
        "Numbers are whole; those without a unit in their name are in thousandths. Some \
         characters and spaces start with other values of their own."
    );
}

pub(crate) fn find_owner(song: &Song, part: &str, lane: Option<&str>) -> Result<Id, String> {
    let is = |name: &str, wanted: &str| name.eq_ignore_ascii_case(wanted);
    let found = song.parts.iter().find(|p| is(&p.name, part));
    let found = found.ok_or_else(|| {
        let names: Vec<&str> = song.parts.iter().map(|p| p.name.as_str()).collect();
        format!("no part {part:?}; there are {}", names.join(", "))
    })?;
    let Some(lane) = lane else {
        return Ok(found.id);
    };
    let lanes = &found.lanes;
    let lane_id = lanes.iter().find(|l| is(&l.name, lane)).map(|l| l.id);
    lane_id.ok_or_else(|| {
        let names: Vec<&str> = lanes.iter().map(|l| l.name.as_str()).collect();
        match names.is_empty() {
            true => format!("{} has no lanes", found.name),
            false => format!("no lane {lane:?}; there are {}", names.join(", ")),
        }
    })
}

/// `name=value`: a whole number, `true`, `false` or a word.
pub(crate) fn setting(text: &str) -> Result<(String, serde_json::Value), String> {
    let (name, value) = text
        .split_once('=')
        .ok_or_else(|| format!("--set takes name=value, not {text:?}"))?;
    let value = match (value.parse::<i64>(), value.parse::<bool>()) {
        (Ok(n), _) => n.into(),
        (_, Ok(on)) => on.into(),
        _ => value.into(),
    };
    Ok((name.to_string(), value))
}

#[derive(Default)]
struct Args {
    part: Option<String>,
    lane: Option<String>,
    kind: Option<EffectKind>,
    id: Option<Id>,
    at: Option<usize>,
    band: Option<usize>,
    blend: Option<i32>,
    bypass: Option<bool>,
    settings: Settings,
}

impl Args {
    /// What to do to effect `id`, settings aside.
    fn switches(&self, effect: Id) -> Vec<Op> {
        let blend = self.blend;
        let blend = blend.map(|blend| Op::SetEffectBlend { effect, blend });
        let bypass = self.bypass;
        let bypass = bypass.map(|bypass| Op::SetEffectBypass { effect, bypass });
        blend.into_iter().chain(bypass).collect()
    }

    fn set(&self, effect: Id) -> Option<Op> {
        let some = !self.settings.is_empty() || self.band.is_some();
        some.then(|| Op::SetEffect {
            effect,
            band: self.band,
            settings: self.settings.clone(),
        })
    }
}

const ACTIONS: [&str; 4] = ["add", "set", "move", "remove"];

pub fn run_effects_cmd(args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut args = args.peekable();
    if args.peek().map(String::as_str) == Some("--kinds") {
        print_kinds();
        return Ok(());
    }
    let path = args.next().filter(|p| !p.starts_with('-'));
    let path = PathBuf::from(path.ok_or("missing the path of a .songproj, or --kinds")?);
    let failed = |e: ProjectError| format!("{}: {e}", path.display());
    let Some(action) = args.next() else {
        if !print_effects(&inspect(&path).map_err(failed)?.document.song) {
            println!("  No effects");
        }
        return Ok(());
    };
    if !ACTIONS.contains(&action.as_str()) {
        return Err(format!("effects needs {}", ACTIONS.join(", ")));
    }
    let (add, set) = (action == "add", action == "set");
    let mut given = Args::default();
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("missing value for {flag}"));
        let bad = |_| format!("{flag} takes a whole number");
        match flag.as_str() {
            "--part" if add => given.part = Some(value()?),
            "--lane" if add => given.lane = Some(value()?),
            "--kind" if add => {
                let name = value()?;
                let kind = EffectKind::from_name(&name);
                given.kind = Some(kind.ok_or_else(|| {
                    let names = EffectKind::ALL.map(EffectKind::name).join(", ");
                    format!("no effect {name:?}; there are {names}")
                })?);
            }
            "--id" if !add => given.id = Some(value()?.parse().map_err(bad)?),
            "--at" if add || action == "move" => given.at = Some(value()?.parse().map_err(bad)?),
            "--band" if add || set => given.band = Some(value()?.parse().map_err(bad)?),
            "--blend" if add || set => given.blend = Some(value()?.parse().map_err(bad)?),
            "--off" if add || set => given.bypass = Some(true),
            "--on" if add || set => given.bypass = Some(false),
            "--set" if add || set => {
                let (name, value) = setting(&value()?)?;
                given.settings.insert(name, value);
            }
            _ => return Err(format!("unexpected argument '{flag}'")),
        }
    }

    let mut project = Project::open(&path).map_err(failed)?;
    let mut ops = Vec::new();
    let label = if add {
        let part = given.part.as_deref().ok_or("missing --part")?;
        let owner = find_owner(project.song(), part, given.lane.as_deref())?;
        let kind = given.kind.ok_or("missing --kind")?;
        let banded = kind.bands() > 0;
        // One step to undo, so the settings of a band go with it: the new
        // effect takes the next id.
        let id = project.document().next_id;
        ops.push(Op::AddEffect {
            owner,
            index: given.at,
            kind,
            settings: match banded || given.band.is_some() {
                true => Settings::new(),
                false => given.settings.clone(),
            },
        });
        if banded && !given.settings.is_empty() {
            given.band.get_or_insert(0);
        }
        if given.band.is_some() {
            ops.extend(given.set(id));
        }
        ops.extend(given.switches(id));
        "Effect added"
    } else {
        let effect = given.id.ok_or("missing --id")?;
        match action.as_str() {
            "set" => {
                ops.extend(given.set(effect));
                ops.extend(given.switches(effect));
                if ops.is_empty() {
                    return Err("nothing to set".to_string());
                }
                "Effect set"
            }
            "move" => {
                let to_index = given.at.ok_or("missing --at")?;
                ops.push(Op::MoveEffect { effect, to_index });
                "Effect moved"
            }
            _ => {
                ops.push(Op::RemoveEffect { effect });
                "Effect removed"
            }
        }
    };
    project.apply(label, &ops).map_err(failed)?;
    println!("{label}");
    print_effects(project.song());
    project.close(WAIT).map_err(failed)
}
