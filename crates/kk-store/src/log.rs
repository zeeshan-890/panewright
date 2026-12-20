use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use kk_ipc::{Actions, LoggedAction};
use serde::Deserialize;
use serde_json::json;

const MAX_BYTES: u64 = 20 * 1024 * 1024;
const MAX_INPUT: usize = 500;
const CHUNK: u64 = 1024 * 1024;
const MAX_LISTED: usize = 200;
/// Numbers of lines in the current file begin here, after those of the older one.
const CURRENT: u64 = 1 << 40;

/// Which lines to list. Empty fields fit everything.
#[derive(Debug, Default)]
pub struct Wanted {
    /// The folder of a project.
    pub project: Option<String>,
    pub tool: Option<String>,
    pub text: String,
    pub since: Option<u64>,
    pub before: Option<u64>,
}

#[derive(Deserialize)]
struct Line {
    time: u64,
    project: String,
    session: String,
    tool: String,
    input: String,
    outcome: String,
}

/// Every tool call of every session, one JSON object per line. Two files of 20 MB at most.
pub struct ActionLog {
    path: PathBuf,
    file: Option<File>,
}

impl ActionLog {
    pub fn new(folder: &Path) -> Self {
        Self { path: folder.join("actions.jsonl"), file: None }
    }

    pub fn write(
        &mut self,
        time: u64,
        project: &str,
        session: &str,
        tool: &str,
        input: &str,
        outcome: &str,
    ) -> io::Result<()> {
        let short: String = mask(input).chars().take(MAX_INPUT).collect();
        let line = json!({"time": time, "project": project, "session": session, "tool": tool,
            "input": short, "outcome": outcome});
        if self
            .file
            .as_ref()
            .and_then(|file| file.metadata().ok())
            .is_some_and(|data| data.len() > MAX_BYTES)
        {
            self.file = None;
            std::fs::rename(&self.path, self.path.with_extension("old.jsonl"))?;
        }
        let file = match &mut self.file {
            Some(file) => file,
            empty => {
                if let Some(folder) = self.path.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                empty.insert(OpenOptions::new().create(true).append(true).open(&self.path)?)
            }
        };
        writeln!(file, "{line}")
    }

    /// Where the log is, for `list`, which reads it without keeping a writer waiting.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// The newest lines that fit. Reads from the end, so that recent lines are found at once.
pub fn list(path: &Path, wanted: &Wanted) -> io::Result<Actions> {
    let text = wanted.text.to_lowercase();
    let mut found = Actions::default();
    let older = path.with_extension("old.jsonl");
    for (path, base) in [(path, CURRENT), (older.as_path(), 0)] {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let mut end = file.metadata()?.len();
        if let Some(before) = wanted.before {
            end = end.min(before.saturating_sub(base));
        }
        while end > 0 {
            let start = end.saturating_sub(CHUNK);
            file.seek(SeekFrom::Start(start))?;
            let mut bytes = Vec::new();
            (&mut file).take(end - start).read_to_end(&mut bytes)?;
            // The chunk can begin inside a line, which then belongs to the next one.
            let skip = match bytes.iter().position(|byte| *byte == b'\n') {
                Some(position) if start > 0 => position + 1,
                _ => 0,
            };
            let mut at = start + bytes.len() as u64;
            let whole = bytes.get(skip..).unwrap_or_default();
            for line in whole.split_inclusive(|byte| *byte == b'\n').rev() {
                at -= line.len() as u64;
                // A line that is not complete, from a crash, is left out.
                let Ok(line) = serde_json::from_slice::<Line>(line) else { continue };
                if wanted.since.is_some_and(|since| line.time < since) {
                    return Ok(found);
                }
                let fits = wanted.project.as_ref().is_none_or(|project| *project == line.project)
                    && wanted.tool.as_ref().is_none_or(|tool| *tool == line.tool)
                    && (text.is_empty()
                        || line.tool.to_lowercase().contains(&text)
                        || line.input.to_lowercase().contains(&text));
                if !fits {
                    continue;
                }
                if found.list.len() == MAX_LISTED {
                    found.more = true;
                    return Ok(found);
                }
                let Line { time, project, session, tool, input, outcome } = line;
                let at = base + at;
                found.list.push(LoggedAction { at, time, project, session, tool, input, outcome });
            }
            end = if skip == 0 { start } else { start + skip as u64 };
        }
    }
    Ok(found)
}

/// Hides values that look like secrets: known key prefixes, and whatever follows names such as
/// `password=` or `Authorization: Bearer`.
pub fn mask(text: &str) -> String {
    const PREFIXES: [&str; 8] =
        ["sk-", "ghp_", "gho_", "github_pat_", "xoxb-", "xoxp-", "AKIA", "eyJ"];
    const NAMES: [&str; 6] = ["password", "passwd", "secret", "token", "api_key", "apikey"];
    let boundary = |c: char| c.is_whitespace() || "\"'`=:,;&()[]{}<>\\".contains(c);
    let mut result = String::with_capacity(text.len());
    // Set after a secret's name, until its value or an unrelated word has been seen.
    let mut hide_next = false;
    for piece in text.split_inclusive(boundary) {
        let word = piece.trim_end_matches(boundary);
        let end = piece.get(word.len()..).unwrap_or_default();
        let lower = word.to_lowercase();
        if word.is_empty() {
            result.push_str(piece);
            continue;
        }
        let known = word.len() >= 16 && PREFIXES.iter().any(|prefix| word.starts_with(prefix));
        let names_secret = NAMES.iter().any(|name| lower.ends_with(name)) && !end.trim().is_empty();
        if known || (hide_next && lower != "bearer" && !names_secret) {
            result.push_str("***");
            result.push_str(end);
            hide_next = false;
            continue;
        }
        hide_next = names_secret || lower == "bearer" || (hide_next && lower == "bearer");
        result.push_str(piece);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_found_from_the_end_and_in_both_files() {
        let folder = std::env::temp_dir().join(format!("kk-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut log = ActionLog::new(&folder);
        for n in 0..300 {
            log.write(n, "C:\\a", "s", "Bash", &format!("old {n}"), "called").unwrap();
        }
        let current = log.path().to_owned();
        log.file = None;
        std::fs::rename(&current, current.with_extension("old.jsonl")).unwrap();
        for n in 300..12_000 {
            let project = if n % 2 == 0 { "C:\\a" } else { "C:\\b" };
            log.write(n, project, "s", "Edit", &"x".repeat(150), "called").unwrap();
        }
        let first = list(&current, &Wanted::default()).unwrap();
        assert_eq!((first.list.len(), first.list[0].time, first.more), (200, 11_999, true));
        // Going on from the last line, in more than one chunk, misses and repeats nothing.
        let mut times = Vec::new();
        let mut wanted = Wanted { project: Some("C:\\a".into()), ..Wanted::default() };
        loop {
            let page = list(&current, &wanted).unwrap();
            times.extend(page.list.iter().map(|line| line.time));
            wanted.before = page.list.last().map(|line| line.at);
            if !page.more {
                break;
            }
        }
        let all: Vec<u64> = (0..12_000).rev().filter(|n| *n < 300 || n % 2 == 0).collect();
        assert_eq!(times, all);
        let one = Wanted { text: "OLD 7".into(), since: Some(75), ..Wanted::default() };
        let found = list(&current, &one).unwrap();
        assert_eq!(found.list.iter().map(|l| l.time).collect::<Vec<_>>(), [79, 78, 77, 76, 75]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn secrets_are_hidden_and_normal_text_is_not() {
        assert_eq!(
            mask("curl -H 'Authorization: Bearer abc123'"),
            "curl -H 'Authorization: Bearer ***'"
        );
        assert_eq!(mask("export API_KEY=hunter2 && ls"), "export API_KEY=*** && ls");
        assert_eq!(mask(r#"{"password":"hunter2","a":1}"#), r#"{"password":"***","a":1}"#);
        let key = format!("sk-{}", "a1".repeat(12));
        assert_eq!(mask(&format!("use {key}")), "use ***");
        assert_eq!(mask("count the tokens in src/token.rs"), "count the tokens in src/token.rs");
    }
}
