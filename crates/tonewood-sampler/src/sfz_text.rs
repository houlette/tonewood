//! The text of an SFZ file: comments, `#define`, `#include`, headers and
//! opcodes. What the opcodes mean is in [`crate::sfz`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::instrument::{read_text, resolve, LoadError};

/// Files inside files, inside files...
const DEEPEST: usize = 16;
/// A real library has a few dozen includes and a few megabytes of text. A file
/// that includes another twice, which does the same, has far more.
const MOST_INCLUDES: usize = 2_000;
const MOST_TEXT: usize = 64 << 20;
const MOST_DEFINES: usize = 10_000;
const LONGEST_NAME: usize = 64;
/// Of an opcode's or a definition's value.
const LONGEST_VALUE: usize = 1_024;

/// Takes the headers and opcodes, in order, with every definition filled in.
pub(crate) trait Sink {
    fn header(&mut self, name: &str);
    fn opcode(&mut self, name: &str, value: &str);
    /// Something that is neither.
    fn stray(&mut self, what: String);
}

struct Reader<'a, S> {
    /// Includes and samples are relative to the main file's folder.
    folder: &'a Path,
    root: &'a Path,
    sink: &'a mut S,
    defines: HashMap<String, String>,
    longest_define: usize,
    /// The files being read, one inside the other.
    open: Vec<PathBuf>,
    includes: usize,
    /// Bytes read and filled in so far.
    text: usize,
}

/// Reads `file`, inside `folder`, and what it includes from inside `root`.
/// Both folders are canonical.
pub(crate) fn read<S: Sink>(
    file: &Path,
    folder: &Path,
    root: &Path,
    sink: &mut S,
) -> Result<(), LoadError> {
    Reader {
        folder,
        root,
        sink,
        defines: HashMap::new(),
        longest_define: 0,
        open: Vec::new(),
        includes: 0,
        text: 0,
    }
    .file(file.to_path_buf())
}

fn is_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// Whether an opcode, such as `key=`, starts here.
fn opcode_starts(text: &str) -> bool {
    let name = text.bytes().take_while(|b| is_name(*b)).count();
    name > 0 && text.as_bytes().get(name) == Some(&b'=')
}

fn directive<'t>(text: &'t str, name: &str) -> Option<&'t str> {
    text.strip_prefix(name)
        .filter(|rest| rest.starts_with([' ', '\t']))
        .map(str::trim_start)
}

/// How long the value at the start of `text` is. It can hold spaces, as sample
/// names do, and ends before the next opcode, header or directive.
fn value_length(text: &str) -> usize {
    let mut after_space = false;
    for (i, b) in text.bytes().enumerate() {
        if b == b'<' {
            return i;
        }
        if b == b' ' || b == b'\t' {
            after_space = true;
        } else if after_space {
            after_space = false;
            // No name starts in the middle of a character.
            let ends = (is_name(b) && opcode_starts(&text[i..]))
                || (b == b'#'
                    && (directive(&text[i..], "#define").is_some()
                        || directive(&text[i..], "#include").is_some()));
            if ends {
                return i;
            }
        }
    }
    text.len()
}

/// Takes the comments out, keeping the line breaks.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('/') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("//") {
            rest = &rest[rest.find(['\n', '\r']).unwrap_or(rest.len())..];
        } else if let Some(inside) = rest.strip_prefix("/*") {
            let end = inside.find("*/");
            let comment = &inside[..end.unwrap_or(inside.len())];
            out.extend(comment.chars().filter(|c| *c == '\n'));
            out.push(' ');
            rest = end.map_or("", |end| &inside[end + 2..]);
        } else {
            out.push('/');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Cuts a text for a message.
pub(crate) fn short(text: &str) -> String {
    let mut out: String = text.chars().take(60).filter(|c| !c.is_control()).collect();
    if out.len() < text.len() {
        out.push_str("...");
    }
    out
}

impl<S: Sink> Reader<'_, S> {
    fn file(&mut self, path: PathBuf) -> Result<(), LoadError> {
        if self.open.contains(&path) {
            return Err(LoadError::Refused(format!(
                "{} includes itself",
                path.display()
            )));
        }
        if self.open.len() >= DEEPEST {
            return Err(LoadError::Refused(format!(
                "includes are more than {DEEPEST} deep at {}",
                path.display()
            )));
        }
        let text = without_comments(&read_text(&path)?);
        self.grow(text.len())?;
        self.open.push(path);
        for (number, line) in text.lines().enumerate() {
            self.line(line.trim(), number + 1)?;
        }
        self.open.pop();
        Ok(())
    }

    /// Counts text towards the limit.
    fn grow(&mut self, bytes: usize) -> Result<(), LoadError> {
        self.text += bytes;
        if self.text > MOST_TEXT {
            return Err(LoadError::Refused(format!(
                "the SFZ is longer than {} MB with its includes and definitions",
                MOST_TEXT >> 20
            )));
        }
        Ok(())
    }

    fn refuse(&self, number: usize, what: &str) -> LoadError {
        let file = self.open.last().map(|p| p.display().to_string());
        LoadError::Refused(format!(
            "{}, line {number}: {what}",
            file.unwrap_or_default()
        ))
    }

    fn line(&mut self, line: &str, number: usize) -> Result<(), LoadError> {
        let mut rest = line;
        while !rest.is_empty() {
            let used = if let Some(inside) = rest.strip_prefix('<') {
                let end = inside
                    .find('>')
                    .ok_or_else(|| self.refuse(number, "a header without its '>'"))?;
                self.sink
                    .header(inside[..end].trim().to_ascii_lowercase().as_str());
                &inside[end + 1..]
            } else if let Some(after) = directive(rest, "#define") {
                self.define(after, number)?
            } else if let Some(after) = directive(rest, "#include") {
                let mut parts = after.splitn(3, '"');
                let (Some(""), Some(name), Some(after)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return Err(self.refuse(number, "#include needs a file name in quotes"));
                };
                self.include(name, number)?;
                after
            } else if opcode_starts(rest) {
                let (name, value) = rest.split_once('=').unwrap_or((rest, ""));
                let length = value_length(value);
                let name = self.fill_in(name, number)?;
                let filled = self.fill_in(value[..length].trim(), number)?;
                self.sink.opcode(&name.to_ascii_lowercase(), &filled);
                &value[length..]
            } else {
                let end = rest.find([' ', '\t', '<']).unwrap_or(rest.len());
                self.sink.stray(format!("'{}'", short(&rest[..end])));
                &rest[end..]
            };
            rest = used.trim_start();
        }
        Ok(())
    }

    fn define<'t>(&mut self, after: &'t str, number: usize) -> Result<&'t str, LoadError> {
        let space = [' ', '\t'];
        let (name, rest) = after.split_once(space).unwrap_or((after, ""));
        let rest = rest.trim_start();
        let end = rest.find(space).unwrap_or(rest.len());
        let name = name.strip_prefix('$').filter(|n| {
            !n.is_empty() && n.len() <= LONGEST_NAME && n.bytes().all(|b| is_name(b) && b != b'$')
        });
        let Some(name) = name else {
            return Err(self.refuse(number, "#define needs a $NAME and a value"));
        };
        let value = self.fill_in(&rest[..end], number)?;
        self.defines.insert(name.to_string(), value);
        self.longest_define = self.longest_define.max(name.len());
        if self.defines.len() > MOST_DEFINES {
            return Err(self.refuse(number, "too many definitions"));
        }
        Ok(&rest[end..])
    }

    fn include(&mut self, name: &str, number: usize) -> Result<(), LoadError> {
        self.includes += 1;
        if self.includes > MOST_INCLUDES {
            return Err(self.refuse(number, "too many includes"));
        }
        let name = self.fill_in(name, number)?;
        let path = resolve(self.root, self.folder, &name)
            .map_err(|e| self.refuse(number, &format!("cannot include '{}': {e}", short(&name))))?;
        self.file(path)
    }

    /// Replaces each `$NAME` by its value: of all the names that fit, the
    /// longest. Values were filled in when they were defined.
    fn fill_in(&mut self, text: &str, number: usize) -> Result<String, LoadError> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            let most = rest.bytes().take_while(|b| is_name(*b)).count();
            let found = (1..=most.min(self.longest_define))
                .rev()
                .find_map(|n| self.defines.get(&rest[..n]).map(|value| (n, value)));
            match found {
                Some((n, value)) => {
                    out.push_str(value);
                    rest = &rest[n..];
                }
                None => out.push('$'),
            }
            if out.len() > LONGEST_VALUE {
                break;
            }
        }
        out.push_str(rest);
        if out.len() > LONGEST_VALUE {
            return Err(self.refuse(number, "a value is too long"));
        }
        self.grow(out.len())?;
        Ok(out)
    }
}
