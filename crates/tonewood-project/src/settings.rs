//! What a setting in a song file can be, for everything that is set by a table
//! of them: effects and instruments.

use std::collections::BTreeMap;

use serde_json::Value;

/// Settings by name, as in song files.
pub type Settings = BTreeMap<String, Value>;

/// One setting of an effect, of a band of one, or of an instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Param {
    /// Ends in its unit, if it has one. Without one, a number is in thousandths.
    pub name: &'static str,
    pub range: Range,
}

/// What a setting can be. The last field is what it is unless set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    Number(i32, i32, i32),
    /// One of these, by its place in the list.
    Choice(&'static [&'static str], i32),
    Switch(bool),
    /// So many organ drawbars, each a digit from 0 to 8, as in "888000000".
    /// As a number, those digits.
    Drawbars(usize, i32),
    /// Where something is on this Mac, from `/` on; empty for nothing.
    Path,
}

pub(crate) const fn number(name: &'static str, low: i32, high: i32, default: i32) -> Param {
    Param {
        name,
        range: Range::Number(low, high, default),
    }
}

pub(crate) const fn choice(
    name: &'static str,
    names: &'static [&'static str],
    default: i32,
) -> Param {
    Param {
        name,
        range: Range::Choice(names, default),
    }
}

pub(crate) const fn switch(name: &'static str, default: bool) -> Param {
    Param {
        name,
        range: Range::Switch(default),
    }
}

pub(crate) const fn drawbars(name: &'static str, count: usize, default: i32) -> Param {
    Param {
        name,
        range: Range::Drawbars(count, default),
    }
}

pub(crate) const fn path(name: &'static str) -> Param {
    Param {
        name,
        range: Range::Path,
    }
}

/// The longest path macOS takes.
const LONGEST_PATH: usize = 1_024;

fn is_path(text: &str) -> bool {
    text.is_empty() || (text.starts_with('/') && text.len() < LONGEST_PATH && !text.contains('\0'))
}

impl Param {
    pub(crate) fn default_value(&self) -> Value {
        match self.range {
            Range::Number(_, _, n) => n.into(),
            Range::Choice(names, i) => names[i as usize].into(),
            Range::Switch(on) => on.into(),
            Range::Drawbars(count, n) => format!("{n:0count$}").into(),
            Range::Path => "".into(),
        }
    }

    pub(crate) fn default_number(&self) -> i32 {
        match self.range {
            Range::Number(_, _, n) | Range::Choice(_, n) | Range::Drawbars(_, n) => n,
            Range::Switch(on) => on.into(),
            Range::Path => 0,
        }
    }

    /// What it is in `settings`, as a number: the default if it is not there, or
    /// not something this version has.
    pub(crate) fn value_in(&self, settings: Option<&Settings>) -> i32 {
        let value = settings.and_then(|s| s.get(self.name));
        value
            .and_then(|v| self.number(v))
            .unwrap_or_else(|| self.default_number())
    }

    /// `value` as in [`Self::value_in`]; `None` if it is not one this version
    /// has. A path has no number and counts as 0.
    pub(crate) fn number(&self, value: &Value) -> Option<i32> {
        match self.range {
            Range::Number(low, high, _) => {
                let n = value.as_i64()?;
                (i64::from(low)..=i64::from(high))
                    .contains(&n)
                    .then_some(n as i32)
            }
            Range::Choice(names, _) => {
                let at = names.iter().position(|n| value.as_str() == Some(n))?;
                Some(at as i32)
            }
            Range::Switch(_) => value.as_bool().map(i32::from),
            Range::Drawbars(count, _) => {
                let bars = value.as_str()?;
                let all = bars.len() == count && bars.bytes().all(|b| (b'0'..=b'8').contains(&b));
                all.then(|| bars.parse().ok())?
            }
            Range::Path => value.as_str().filter(|p| is_path(p)).map(|_| 0),
        }
    }

    /// Of a choice only that it is a name: a newer version may have more.
    fn check(&self, value: &Value) -> Result<(), String> {
        let ok = match self.range {
            Range::Choice(..) => value.as_str().is_some_and(|s| !s.trim().is_empty()),
            _ => self.number(value).is_some(),
        };
        if ok {
            return Ok(());
        }
        Err(match self.range {
            Range::Number(low, high, _) => format!(
                "{} must be a whole number from {low} to {high}, not {value}",
                self.name
            ),
            Range::Choice(..) => format!("{} must be a name, not {value}", self.name),
            Range::Switch(_) => format!("{} must be true or false, not {value}", self.name),
            Range::Drawbars(count, _) => format!(
                "{} must be {count} digits from 0 to 8, not {value}",
                self.name
            ),
            Range::Path => format!("{} must be a path from / on, not {value}", self.name),
        })
    }
}

fn find(params: &'static [Param], name: &str) -> Option<&'static Param> {
    params.iter().find(|p| p.name == name)
}

/// Refuses a setting that `kind` does not have in this version, or does not
/// allow.
pub(crate) fn check_new(
    kind: &str,
    params: &'static [Param],
    settings: &Settings,
) -> Result<(), String> {
    for (name, value) in settings {
        let param = find(params, name).ok_or_else(|| format!("{kind} has no setting {name:?}"))?;
        param.check(value)?;
        if let (Range::Choice(..), None) = (param.range, param.number(value)) {
            return Err(format!("{name} cannot be {value}"));
        }
    }
    Ok(())
}

/// Refuses stored values outside their range. Settings and choices that this
/// version does not know pass.
pub(crate) fn check(params: &'static [Param], settings: &Settings) -> Result<(), String> {
    let mut known = settings
        .iter()
        .filter_map(|(name, value)| Some((find(params, name)?, value)));
    known.try_for_each(|(param, value)| param.check(value))
}

/// What of `settings` this version does not have, as `name` or `name = value`.
pub(crate) fn unknown(params: &'static [Param], settings: &Settings) -> Vec<String> {
    let each = settings
        .iter()
        .filter_map(|(name, value)| match find(params, name) {
            None => Some(name.clone()),
            Some(p) if p.number(value).is_none() => Some(format!("{name} = {value}")),
            Some(_) => None,
        });
    each.collect()
}
