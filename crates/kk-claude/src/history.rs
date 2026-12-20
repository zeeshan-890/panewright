//! Reads the CLI's saved conversations. Never writes to them. Files can be over 1 GB, so they
//! are only ever read in pieces from the end.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

const CHUNK: u64 = 256 * 1024;
/// Longer lines are read in parts, which then count as damaged records.
const MAX_LINE: u64 = 64 * 1024 * 1024;
/// Records above this size, mostly images, are left out.
const MAX_RECORD: usize = 1024 * 1024;
/// Most bytes read for one page, however few records they contain.
const MAX_PAGE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug)]
pub struct Page {
    /// Oldest first.
    pub records: Vec<Value>,
    /// Pass as `before` to get the previous page. `None` at the start of the conversation.
    pub earlier: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub modified_ms: u64,
    pub bytes: u64,
}

/// Where a message is in a conversation, and what came before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The byte where the record of the message begins.
    pub offset: u64,
    /// Claude's last message before it. `None` if it was the first.
    pub after: Option<String>,
}

/// Finds a user message by its id.
pub fn find(path: &Path, id: &str) -> io::Result<Option<Place>> {
    let mut file = BufReader::with_capacity(CHUNK as usize, File::open(path)?);
    let (mut offset, mut after, mut line) = (0, None, Vec::new());
    loop {
        line.clear();
        let read = (&mut file).take(MAX_LINE).read_until(b'\n', &mut line)? as u64;
        if read == 0 {
            return Ok(None);
        }
        // Most lines are large and irrelevant, so look before parsing.
        if contains(&line, id.as_bytes()) || contains(&line, b"\"assistant\"") {
            let record: Value = serde_json::from_slice(&line).unwrap_or_default();
            let text = |key: &str| record.get(key).and_then(Value::as_str);
            let side = record.get("isSidechain").and_then(Value::as_bool) == Some(true);
            match (text("type"), text("uuid")) {
                (Some("user"), Some(found)) if found == id => {
                    return Ok(Some(Place { offset, after }));
                }
                (Some("assistant"), Some(found)) if !side => after = Some(found.to_owned()),
                _ => {}
            }
        }
        offset += read;
    }
}

fn contains(line: &[u8], part: &[u8]) -> bool {
    let Some((first, rest)) = part.split_first() else { return true };
    let mut left = line;
    while let Some(at) = left.iter().position(|byte| byte == first) {
        left = left.get(at + 1..).unwrap_or_default();
        if left.starts_with(rest) {
            return true;
        }
    }
    false
}

/// The folder where the CLI keeps the conversations of a project.
pub fn conversations_folder(home: &Path, project: &Path) -> PathBuf {
    let name: String = project
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    home.join(".claude/projects").join(name)
}

/// Reads up to `limit` displayable records that end before the byte offset `before`.
pub fn read_page(path: &Path, before: Option<u64>, limit: usize) -> io::Result<Page> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let end = before.unwrap_or(length).min(length);
    let mut start = end;
    let mut records = Vec::new();
    // Bytes after the first newline of what was read so far belong to lines already handled.
    let mut partial: Vec<u8> = Vec::new();
    let mut partial_too_long = false;
    let mut line_start = end;
    while start > 0 && records.len() < limit && end - start < MAX_PAGE_BYTES {
        let size = CHUNK.min(start);
        start -= size;
        let mut chunk = vec![0; size as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut chunk)?;
        // Walk backwards over the newlines in this chunk.
        while let Some(at) = chunk.iter().rposition(|byte| *byte == b'\n') {
            let mut line = chunk.split_off(at + 1);
            chunk.truncate(at);
            line_start = start + at as u64 + 1;
            if !partial_too_long && line.len() + partial.len() <= MAX_RECORD {
                line.append(&mut partial);
                records.extend(displayable(&line));
            }
            partial.clear();
            partial_too_long = false;
            if records.len() >= limit {
                break;
            }
        }
        if records.len() >= limit {
            break;
        }
        if partial_too_long || chunk.len() + partial.len() > MAX_RECORD {
            partial_too_long = true;
            partial.clear();
        } else {
            chunk.append(&mut partial);
            partial = chunk;
        }
    }
    if start == 0 && records.len() < limit {
        if !partial_too_long {
            records.extend(displayable(&partial));
        }
        line_start = 0;
    } else if end - start >= MAX_PAGE_BYTES && line_start == end {
        // One enormous record filled the whole budget. Continue before it next time.
        line_start = start;
    }
    records.reverse();
    Ok(Page { records, earlier: (line_start > 0).then_some(line_start) })
}

fn displayable(line: &[u8]) -> Option<Value> {
    let record: Value = serde_json::from_slice(line).ok()?;
    let kind = record.get("type")?.as_str()?;
    let hidden = |key: &str| record.get(key).and_then(Value::as_bool) == Some(true);
    let wanted =
        matches!(kind, "user" | "assistant") && !hidden("isSidechain") && !hidden("isMeta");
    wanted.then_some(record)
}

/// Lists a project's conversations, newest first. Reads only the ends of each file.
pub fn list(folder: &Path, limit: usize) -> Vec<Conversation> {
    let mut found: Vec<(PathBuf, u64, u64)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|end| end == "jsonl"))
        .filter_map(|entry| {
            let data = entry.metadata().ok()?;
            let modified = data.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some((entry.path(), modified.as_millis() as u64, data.len()))
        })
        .collect();
    found.sort_by_key(|(_, modified, _)| std::cmp::Reverse(*modified));
    found
        .into_iter()
        .filter_map(|(path, modified_ms, bytes)| {
            let id = path.file_stem()?.to_str()?.to_owned();
            Some(Conversation { id, title: title(&path, bytes)?, modified_ms, bytes })
        })
        .take(limit)
        .collect()
}

/// `None` for files without a real message.
fn title(path: &Path, bytes: u64) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut read = |from: u64| {
        let mut part = Vec::new();
        file.seek(SeekFrom::Start(from)).ok()?;
        (&mut file).take(64 * 1024).read_to_end(&mut part).ok()?;
        Some(String::from_utf8_lossy(&part).into_owned())
    };
    let tail = read(bytes.saturating_sub(64 * 1024))?;
    let named = |text: &str, kind: &str, key: &str| {
        text.lines().rev().find_map(|line| {
            // A cheap check first: most lines are large and irrelevant.
            let record: Value = line.contains(kind).then(|| serde_json::from_str(line).ok())??;
            (record.get("type")? == kind).then(|| Some(record.get(key)?.as_str()?.to_owned()))?
        })
    };
    let head = read(0)?;
    named(&tail, "custom-title", "customTitle")
        .or_else(|| named(&tail, "ai-title", "aiTitle"))
        .or_else(|| named(&head, "ai-title", "aiTitle"))
        .or_else(|| {
            head.lines().filter_map(|line| displayable(line.as_bytes())).find_map(|record| {
                let content = record.pointer("/message/content")?;
                let text = content.as_str().or_else(|| content.pointer("/0/text")?.as_str())?;
                let text = text.trim();
                (!text.is_empty() && !text.starts_with('<'))
                    .then(|| text.chars().take(80).collect())
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fmt::Write as _;

    fn write(name: &str, text: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("kk-{name}-{}.jsonl", std::process::id()));
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn pages_cover_everything_once_and_in_order() {
        let mut text = String::new();
        for number in 0..1000 {
            let padding = "x".repeat(number * 7 % 3000);
            let record = json!({"type": "user", "n": number, "message": {"content": padding}});
            writeln!(text, "{record}").unwrap();
            writeln!(text, "{}", json!({"type": "something-else"})).unwrap();
        }
        writeln!(text, "{}", json!({"type": "user", "big": "x".repeat(MAX_RECORD + 5)})).unwrap();
        writeln!(text, "{}", json!({"type": "assistant", "n": 1000})).unwrap();
        let path = write("pages", &text);

        let mut seen = Vec::new();
        let mut before = None;
        loop {
            let page = read_page(&path, before, 64).unwrap();
            let numbers = page.records.iter().map(|record| record["n"].as_u64().unwrap());
            seen.splice(0..0, numbers);
            before = page.earlier;
            if before.is_none() {
                break;
            }
        }
        std::fs::remove_file(path).unwrap();
        assert_eq!(seen, (0..=1000).collect::<Vec<u64>>());
    }

    #[test]
    fn half_written_and_hidden_records_are_skipped() {
        let hidden = json!({"type": "user", "isMeta": true});
        let path =
            write("half", &format!("{hidden}\n{{\"type\":\"user\",\"n\":1}}\n{{\"type\":\"us"));
        let page = read_page(&path, None, 10).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.earlier, None);
    }

    #[test]
    fn folder_names_match_the_cli() {
        let folder = conversations_folder(Path::new("h"), Path::new(r"c:\Users\A b\x_y"));
        assert!(folder.ends_with("c--Users-A-b-x-y"));
    }
}
