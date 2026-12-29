//! Persistent user-named I/O aliases (Spec Section 2.2), keyed by device UID,
//! direction and channel index. Non-real-time.
//!
//! # File format (version 1)
//!
//! UTF-8, one entry per line, ending with the entry count so truncation is
//! detected:
//!
//! ```text
//! tonewood-io-aliases v1
//! input "device-uid" 0 mic "Vocal \"main\" mic"
//! output "device-uid" 10 headphones "Phones L"
//! end 2
//! ```
//!
//! Strings escape `\\`, `\"`, `\n`, `\r`, `\t` and other control characters
//! as `\u{hex}`. A file that does not parse, or has a newer version, is
//! reported and [`IoAliases::save`] refuses to replace it.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::monitor::{InputKind, OutputRole};

const MAGIC: &str = "tonewood-io-aliases v";
const VERSION: u32 = 1;

/// Name and kind of one input channel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputAlias {
    pub name: String,
    pub kind: InputKind,
}

/// Name and role of one output channel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutputAlias {
    pub name: String,
    pub role: OutputRole,
}

#[derive(Debug)]
pub enum AliasError {
    Io(io::Error),
    /// 1-based line of the first problem.
    Corrupt {
        line: usize,
        reason: &'static str,
    },
    /// Written by a newer Tonewood.
    NewerVersion(u32),
}

impl fmt::Display for AliasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AliasError::Io(e) => write!(f, "I/O alias file: {e}"),
            AliasError::Corrupt { line, reason } => {
                write!(f, "I/O alias file is corrupt at line {line}: {reason}")
            }
            AliasError::NewerVersion(v) => {
                write!(f, "I/O alias file version {v} is newer than {VERSION}")
            }
        }
    }
}

impl std::error::Error for AliasError {}

impl From<io::Error> for AliasError {
    fn from(e: io::Error) -> Self {
        AliasError::Io(e)
    }
}

type Key = (String, u32);

/// The alias table. Channels without an entry are Unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IoAliases {
    inputs: BTreeMap<Key, InputAlias>,
    outputs: BTreeMap<Key, OutputAlias>,
}

const INPUT_KINDS: [(&str, InputKind); 5] = [
    ("mic", InputKind::Mic),
    ("instrument", InputKind::Instrument),
    ("line", InputKind::Line),
    ("digital", InputKind::Digital),
    ("unknown", InputKind::Unknown),
];

const OUTPUT_ROLES: [(&str, OutputRole); 4] = [
    ("mains", OutputRole::Mains),
    ("headphones", OutputRole::Headphones),
    ("other", OutputRole::Other),
    ("unknown", OutputRole::Unknown),
];

fn word_for<T: PartialEq>(table: &[(&'static str, T)], value: T) -> &'static str {
    table
        .iter()
        .find(|(_, v)| *v == value)
        .map_or("unknown", |(w, _)| w)
}

impl IoAliases {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_input(&mut self, device_uid: &str, channel: u32, alias: InputAlias) {
        self.inputs.insert((device_uid.to_string(), channel), alias);
    }

    pub fn set_output(&mut self, device_uid: &str, channel: u32, alias: OutputAlias) {
        self.outputs
            .insert((device_uid.to_string(), channel), alias);
    }

    pub fn input(&self, device_uid: &str, channel: u32) -> Option<&InputAlias> {
        self.inputs.get(&(device_uid.to_string(), channel))
    }

    pub fn output(&self, device_uid: &str, channel: u32) -> Option<&OutputAlias> {
        self.outputs.get(&(device_uid.to_string(), channel))
    }

    /// Every named input, by device and channel.
    pub fn inputs(&self) -> impl Iterator<Item = (&str, u32, &InputAlias)> {
        self.inputs
            .iter()
            .map(|((uid, ch), a)| (uid.as_str(), *ch, a))
    }

    /// Every named output, by device and channel.
    pub fn outputs(&self) -> impl Iterator<Item = (&str, u32, &OutputAlias)> {
        self.outputs
            .iter()
            .map(|((uid, ch), a)| (uid.as_str(), *ch, a))
    }

    pub fn input_kind(&self, device_uid: &str, channel: u32) -> InputKind {
        self.input(device_uid, channel)
            .map_or(InputKind::Unknown, |a| a.kind)
    }

    pub fn output_role(&self, device_uid: &str, channel: u32) -> OutputRole {
        self.output(device_uid, channel)
            .map_or(OutputRole::Unknown, |a| a.role)
    }

    /// Adds the MOTU UltraLite-mk3 Hybrid channel names (10 in / 14 out) for
    /// channels that have no entry yet.
    ///
    /// **The CoreAudio channel order is unverified** (no hardware was tested),
    /// so every kind and role is Unknown until the user confirms it; the
    /// safety latch therefore treats every input as a possible microphone.
    pub fn apply_motu_ultralite_mk3_template(&mut self, device_uid: &str) {
        for (ch, name) in (0..).zip(MOTU_ULTRALITE_MK3_INPUTS) {
            self.inputs
                .entry((device_uid.to_string(), ch))
                .or_insert_with(|| InputAlias {
                    name: name.to_string(),
                    kind: InputKind::Unknown,
                });
        }
        for (ch, name) in (0..).zip(MOTU_ULTRALITE_MK3_OUTPUTS) {
            self.outputs
                .entry((device_uid.to_string(), ch))
                .or_insert_with(|| OutputAlias {
                    name: name.to_string(),
                    role: OutputRole::Unknown,
                });
        }
    }

    fn encode(&self) -> String {
        let mut out = format!("{MAGIC}{VERSION}\n");
        for ((uid, ch), a) in &self.inputs {
            let kind = word_for(&INPUT_KINDS, a.kind);
            out += &format!("input {} {ch} {kind} {}\n", quote(uid), quote(&a.name));
        }
        for ((uid, ch), a) in &self.outputs {
            let role = word_for(&OUTPUT_ROLES, a.role);
            out += &format!("output {} {ch} {role} {}\n", quote(uid), quote(&a.name));
        }
        out += &format!("end {}\n", self.inputs.len() + self.outputs.len());
        out
    }

    fn decode(bytes: &[u8]) -> Result<Self, AliasError> {
        let corrupt = |line, reason| AliasError::Corrupt { line, reason };
        // The version is checked first: a newer format may not parse at all.
        let header_end = bytes.iter().position(|&b| b == b'\n');
        let header = header_end
            .and_then(|end| std::str::from_utf8(&bytes[..end]).ok())
            .ok_or_else(|| corrupt(1, "missing header"))?;
        let version: u32 = header
            .trim_end()
            .strip_prefix(MAGIC)
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| corrupt(1, "not an alias file"))?;
        if version > VERSION {
            return Err(AliasError::NewerVersion(version));
        }
        if version != VERSION {
            return Err(corrupt(1, "unsupported version"));
        }
        let text = std::str::from_utf8(bytes).map_err(|_| corrupt(1, "not UTF-8"))?;

        let mut table = Self::new();
        let mut entries = 0_usize;
        let mut ended = false;
        for (number, line) in (1..).zip(text.lines()).skip(1) {
            if ended {
                return Err(corrupt(number, "content after end"));
            }
            if let Some(count) = line.strip_prefix("end ") {
                if count.parse() != Ok(entries) {
                    return Err(corrupt(number, "entry count mismatch"));
                }
                ended = true;
                continue;
            }
            table
                .decode_entry(line)
                .map_err(|reason| corrupt(number, reason))?;
            entries += 1;
        }
        if !ended || !text.ends_with('\n') {
            return Err(corrupt(text.lines().count(), "truncated"));
        }
        Ok(table)
    }

    fn decode_entry(&mut self, line: &str) -> Result<(), &'static str> {
        let (direction, rest) = line.split_once(' ').ok_or("malformed entry")?;
        let (uid, rest) = unquote(rest)?;
        let rest = rest.strip_prefix(' ').ok_or("missing channel")?;
        let (channel, rest) = rest.split_once(' ').ok_or("missing channel")?;
        let channel: u32 = channel.parse().map_err(|_| "bad channel")?;
        let (word, rest) = rest.split_once(' ').ok_or("missing kind")?;
        let (name, rest) = unquote(rest)?;
        if !rest.is_empty() {
            return Err("trailing text");
        }
        let key = (uid, channel);
        let duplicate = match direction {
            "input" => {
                let kind = INPUT_KINDS
                    .iter()
                    .find(|(w, _)| *w == word)
                    .ok_or("unknown input kind")?
                    .1;
                self.inputs.insert(key, InputAlias { name, kind }).is_some()
            }
            "output" => {
                let role = OUTPUT_ROLES
                    .iter()
                    .find(|(w, _)| *w == word)
                    .ok_or("unknown output role")?
                    .1;
                self.outputs
                    .insert(key, OutputAlias { name, role })
                    .is_some()
            }
            _ => return Err("unknown direction"),
        };
        if duplicate {
            return Err("duplicate channel");
        }
        Ok(())
    }

    /// Reads `path`. A missing file is an empty table.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, AliasError> {
        match fs::read(path) {
            Ok(bytes) => Self::decode(&bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::new()),
            Err(e) => Err(e.into()),
        }
    }

    /// Atomically replaces `path` (temporary file, sync, rename).
    ///
    /// An existing file that [`Self::load`] rejects is left untouched and its
    /// error returned; move it aside to start over.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), AliasError> {
        let path = path.as_ref();
        Self::load(path)?;
        let temp = temp_path(path);
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .and_then(|mut file| {
                file.write_all(self.encode().as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&temp, path));
        if let Err(e) = written {
            let _ = fs::remove_file(&temp);
            return Err(e.into());
        }
        // Makes the rename itself durable; not every platform allows it.
        let dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        if let Ok(dir) = File::open(dir) {
            let _ = dir.sync_all();
        }
        Ok(())
    }
}

fn temp_path(path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{}.{n}.tmp", std::process::id()));
    PathBuf::from(name)
}

fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out += "\\\\",
            '"' => out += "\\\"",
            '\n' => out += "\\n",
            '\r' => out += "\\r",
            '\t' => out += "\\t",
            c if c.is_control() => out += &format!("\\u{{{:x}}}", c as u32),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Parses a quoted string at the start of `s`; returns it and what follows.
fn unquote(s: &str) -> Result<(String, &str), &'static str> {
    const BAD: &str = "bad escape";
    let mut chars = s.strip_prefix('"').ok_or("missing quote")?.chars();
    let mut out = String::new();
    loop {
        match chars.next().ok_or("unterminated string")? {
            '"' => return Ok((out, chars.as_str())),
            '\\' => match chars.next().ok_or(BAD)? {
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let body = chars.as_str().strip_prefix('{').ok_or(BAD)?;
                    let (hex, rest) = body.split_once('}').ok_or(BAD)?;
                    let code = u32::from_str_radix(hex, 16).map_err(|_| BAD)?;
                    out.push(char::from_u32(code).ok_or(BAD)?);
                    chars = rest.chars();
                }
                _ => return Err(BAD),
            },
            c => out.push(c),
        }
    }
}

/// UltraLite-mk3 Hybrid input names. Order unverified on hardware.
pub const MOTU_ULTRALITE_MK3_INPUTS: [&str; 10] = [
    "Mic/Inst 1",
    "Mic/Inst 2",
    "Analog In 3",
    "Analog In 4",
    "Analog In 5",
    "Analog In 6",
    "Analog In 7",
    "Analog In 8",
    "S/PDIF In L",
    "S/PDIF In R",
];

/// UltraLite-mk3 Hybrid output names. Order unverified on hardware.
pub const MOTU_ULTRALITE_MK3_OUTPUTS: [&str; 14] = [
    "Analog Out 1",
    "Analog Out 2",
    "Analog Out 3",
    "Analog Out 4",
    "Analog Out 5",
    "Analog Out 6",
    "Analog Out 7",
    "Analog Out 8",
    "Main Out L",
    "Main Out R",
    "Phones L",
    "Phones R",
    "S/PDIF Out L",
    "S/PDIF Out R",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tonewood_alias_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn awkward() -> IoAliases {
        let mut a = IoAliases::new();
        let names = [
            "Vocal \"main\"",
            "line\nbreak\r\ttab",
            "back\\slash \\n",
            "Gesang \u{00fc} \u{1F3A4} \u{2028}",
            "nul\0bell\u{7}del\u{7f}nel\u{85}",
            "",
            "end 3",
        ];
        for (ch, name) in (0..).zip(names) {
            a.set_input(
                "uid \"x\"\n1",
                ch,
                InputAlias {
                    name: name.to_string(),
                    kind: InputKind::Mic,
                },
            );
            a.set_output(
                "uid2",
                ch,
                OutputAlias {
                    name: name.to_string(),
                    role: OutputRole::Headphones,
                },
            );
        }
        a
    }

    #[test]
    fn round_trips_awkward_names_and_replaces_atomically() {
        let d = dir("roundtrip");
        let path = d.join("aliases.txt");
        assert_eq!(IoAliases::load(&path).expect("missing"), IoAliases::new());
        let a = awkward();
        a.save(&path).expect("save");
        assert_eq!(IoAliases::load(&path).expect("load"), a);
        let mut b = a.clone();
        b.apply_motu_ultralite_mk3_template("motu");
        b.save(&path).expect("replace");
        assert_eq!(IoAliases::load(&path).expect("load"), b);
        assert_eq!(fs::read_dir(&d).expect("dir").count(), 1, "no temp files");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn corrupt_and_newer_files_are_errors_and_never_overwritten() {
        let d = dir("corrupt");
        let path = d.join("aliases.txt");
        let good = awkward().encode();
        let mut bad: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"garbage\n".to_vec(),
            b"tonewood-io-aliases v0\nend 0\n".to_vec(),
            b"tonewood-io-aliases v1\n".to_vec(),
            b"tonewood-io-aliases v1\nend 1\n".to_vec(),
            b"tonewood-io-aliases v1\nend 0\nextra\n".to_vec(),
            b"tonewood-io-aliases v1\ninput \"u\" 0 banjo \"n\"\nend 1\n".to_vec(),
            b"tonewood-io-aliases v1\ninput \"u\" 0 mic \"n\nend 1\n".to_vec(),
            b"tonewood-io-aliases v1\ninput \"u\" 0 mic \"\\q\"\nend 1\n".to_vec(),
            b"tonewood-io-aliases v1\ninput \"u\" 0 mic \"\"\ninput \"u\" 0 line \"\"\nend 2\n"
                .to_vec(),
            b"tonewood-io-aliases v1\n\xff\nend 1\n".to_vec(),
        ];
        // Every truncation of a good file.
        bad.extend((0..good.len()).map(|n| good.as_bytes()[..n].to_vec()));
        for bytes in bad {
            fs::write(&path, &bytes).expect("write");
            let shown = String::from_utf8_lossy(&bytes).into_owned();
            assert!(
                matches!(IoAliases::load(&path), Err(AliasError::Corrupt { .. })),
                "{shown:?}"
            );
            assert!(awkward().save(&path).is_err());
            assert_eq!(fs::read(&path).expect("read"), bytes, "untouched");
        }
        let newer = b"tonewood-io-aliases v2\n\x00\x01binary".to_vec();
        fs::write(&path, &newer).expect("write");
        assert!(matches!(
            IoAliases::load(&path),
            Err(AliasError::NewerVersion(2))
        ));
        assert!(matches!(
            awkward().save(&path),
            Err(AliasError::NewerVersion(2))
        ));
        assert_eq!(fs::read(&path).expect("read"), newer);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn unlisted_channels_and_the_motu_template_are_unknown() {
        let mut a = IoAliases::new();
        a.set_input(
            "motu",
            0,
            InputAlias {
                name: "My mic".into(),
                kind: InputKind::Mic,
            },
        );
        a.apply_motu_ultralite_mk3_template("motu");
        assert_eq!(a.input("motu", 0).expect("kept").name, "My mic");
        for ch in 1..10 {
            assert!(a.input("motu", ch).is_some());
            assert_eq!(a.input_kind("motu", ch), InputKind::Unknown);
        }
        for ch in 0..14 {
            assert!(a.output("motu", ch).is_some());
            assert_eq!(a.output_role("motu", ch), OutputRole::Unknown);
        }
        assert_eq!(a.input_kind("other", 0), InputKind::Unknown);
        assert_eq!(a.output_role("motu", 14), OutputRole::Unknown);
    }
}
