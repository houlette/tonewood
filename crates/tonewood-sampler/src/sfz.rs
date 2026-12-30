//! SFZ files: headers that inherit from each other, and which opcodes there
//! were that nothing here understands.

use std::path::Path;

use crate::instrument::{LoadError, LoadReport};
use crate::region::{Applied, RegionSpec};
use crate::sfz_text::{read, short, Sink};

/// Real libraries have up to some ten thousand.
pub(crate) const MOST_REGIONS: usize = 32_768;
const LONGEST_PATH: usize = 1_024;

/// Regions as written, and how the controllers stand at the start.
#[derive(Debug)]
pub(crate) struct Parsed {
    pub regions: Vec<RegionSpec>,
    pub controllers: [u8; 128],
}

/// The controllers before the instrument sets any: volume, pan and expression
/// are where MIDI has them.
pub(crate) fn resting_controllers() -> [u8; 128] {
    let mut cc = [0; 128];
    (cc[7], cc[10], cc[11]) = (100, 64, 127);
    cc
}

/// What the opcodes that follow a header belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Under {
    Control,
    /// Global, master and group: 0, 1 and 2.
    Level(usize),
    Region,
    /// One that does not matter here.
    Other,
}

struct Builder<'a> {
    report: &'a mut LoadReport,
    under: Under,
    /// Each starts as a copy of the one before.
    levels: [RegionSpec; 3],
    region: RegionSpec,
    regions: Vec<RegionSpec>,
    too_many: bool,
    default_path: String,
    note_offset: i32,
    octave_offset: i32,
    controllers: [u8; 128],
}

impl Builder<'_> {
    fn finish_region(&mut self) {
        if self.under != Under::Region {
            return;
        }
        self.under = Under::Other;
        let mut region = std::mem::take(&mut self.region);
        let Some(sample) = &region.sample else {
            self.report.problem("a region without a sample".to_string());
            return;
        };
        if !sample.starts_with('*') {
            if self.default_path.len() + sample.len() > LONGEST_PATH {
                self.report.problem("a sample's path is too long".into());
                return;
            }
            region.sample = Some(format!("{}{sample}", self.default_path).into());
        }
        region.shift_keys(self.note_offset + 12 * self.octave_offset);
        if self.regions.len() < MOST_REGIONS {
            self.regions.push(region);
        } else {
            self.too_many = true;
        }
    }

    fn control(&mut self, name: &str, value: &str) -> Applied {
        let whole = |low, high| value.parse::<i32>().ok().map(|x| x.clamp(low, high));
        let done = match name {
            "default_path" => {
                self.default_path = value.to_string();
                Some(())
            }
            "note_offset" => whole(-127, 127).map(|x| self.note_offset = x),
            "octave_offset" => whole(-10, 10).map(|x| self.octave_offset = x),
            _ => {
                let cc = name.strip_prefix("set_cc").and_then(|n| n.parse().ok());
                match cc.and_then(|cc: usize| self.controllers.get_mut(cc)) {
                    Some(place) => whole(0, 127).map(|x| *place = x as u8),
                    None => return Applied::Unknown,
                }
            }
        };
        done.map_or(Applied::BadValue, |()| Applied::Yes)
    }
}

/// Names for people, which change nothing.
fn is_label(name: &str) -> bool {
    name.starts_with("label_") || name.ends_with("_label") || name.starts_with("hint_")
}

impl Sink for Builder<'_> {
    fn header(&mut self, name: &str) {
        self.finish_region();
        let level = match name {
            "region" => {
                self.region = self.levels[2].clone();
                self.under = Under::Region;
                return;
            }
            "global" => 0,
            "master" => 1,
            "group" => 2,
            "control" => {
                self.under = Under::Control;
                return;
            }
            other => {
                self.under = Under::Other;
                self.report.ignored(&format!("<{}>", short(other)));
                return;
            }
        };
        self.under = Under::Level(level);
        let above = match level {
            0 => RegionSpec::default(),
            _ => self.levels[level - 1].clone(),
        };
        self.levels[level..].fill(above);
    }

    fn opcode(&mut self, name: &str, value: &str) {
        if is_label(name) {
            return;
        }
        let applied = match self.under {
            Under::Control => self.control(name, value),
            Under::Region => self.region.apply(name, value),
            // A region right after it has no group of its own.
            Under::Level(level) => {
                let applied = self.levels[level].apply(name, value);
                for i in level + 1..self.levels.len() {
                    self.levels[i].apply(name, value);
                }
                applied
            }
            Under::Other => return,
        };
        match applied {
            Applied::Yes => {}
            Applied::Unknown => self.report.ignored(&short(name)),
            Applied::BadValue => {
                self.report
                    .problem(format!("{}={} is ignored", short(name), short(value)))
            }
        }
    }

    fn stray(&mut self, what: String) {
        if self.under != Under::Other {
            self.report.problem(format!("{what} is not an opcode"));
        }
    }
}

/// Reads an SFZ file. `folder` holds it, `root` everything it may use; both
/// are canonical.
pub(crate) fn parse(
    file: &Path,
    folder: &Path,
    root: &Path,
    report: &mut LoadReport,
) -> Result<Parsed, LoadError> {
    let mut builder = Builder {
        report,
        under: Under::Other,
        levels: Default::default(),
        region: RegionSpec::default(),
        regions: Vec::new(),
        too_many: false,
        default_path: String::new(),
        note_offset: 0,
        octave_offset: 0,
        controllers: resting_controllers(),
    };
    read(file, folder, root, &mut builder)?;
    builder.finish_region();
    if builder.too_many {
        return Err(LoadError::Refused(format!(
            "more than {MOST_REGIONS} regions"
        )));
    }
    Ok(Parsed {
        regions: builder.regions,
        controllers: builder.controllers,
    })
}
