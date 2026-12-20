//! Searches the text of files. Skips what `.gitignore` names, as most search tools do.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};
use ignore::{WalkBuilder, WalkState};
use kk_ipc::{FoundFile, FoundLine};

use crate::{FileError, list::SKIPPED};

pub const MAX_LINES: usize = 2000;
const MAX_PER_FILE: usize = 200;
/// How much of a line is shown.
const MAX_SHOWN: usize = 250;
const MAX_FILE: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Query {
    pub text: String,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

fn matcher(query: &Query) -> Result<RegexMatcher, FileError> {
    let mut builder = RegexMatcherBuilder::new();
    builder.case_insensitive(!query.case).word(query.word).fixed_strings(!query.regex);
    let built = builder.line_terminator(Some(b'\n')).build(&query.text);
    built.map_err(|error| FileError::Pattern(error.to_string()))
}

/// Finds lines in one project. `found` receives each file with matches, from several threads, and
/// returns whether to go on. `lines` counts across projects. Returns whether everything was read.
pub fn search(
    root: &Path,
    query: &Query,
    lines: &AtomicUsize,
    found: impl Fn(FoundFile) -> bool + Sync,
) -> Result<bool, FileError> {
    let matcher = matcher(query)?;
    let threads = std::thread::available_parallelism().map_or(2, |count| count.get().min(6));
    let walk = WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .follow_links(false)
        .max_filesize(Some(MAX_FILE))
        .threads(threads)
        .filter_entry(|entry| {
            entry.depth() == 0 || !SKIPPED.iter().any(|skipped| entry.file_name() == *skipped)
        })
        .build_parallel();
    let complete = AtomicUsize::new(1);
    walk.run(|| {
        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(0))
            .line_number(true)
            .build();
        let (matcher, found, complete) = (&matcher, &found, &complete);
        Box::new(move |entry| {
            let stop = || {
                complete.store(0, Ordering::Relaxed);
                WalkState::Quit
            };
            let Ok(entry) = entry else { return WalkState::Continue };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                return WalkState::Continue;
            }
            if lines.load(Ordering::Relaxed) >= MAX_LINES {
                return stop();
            }
            let mut file = Lines { matcher, list: Vec::new(), more: false };
            // Files that cannot be read, such as locked ones, are left out.
            let _ = searcher.search_path(matcher, entry.path(), &mut file);
            if file.list.is_empty() {
                return WalkState::Continue;
            }
            let Some(path) = crate::relative(root, entry.path()) else {
                return WalkState::Continue;
            };
            lines.fetch_add(file.list.len(), Ordering::Relaxed);
            if found(FoundFile { path, lines: file.list, more: file.more }) {
                WalkState::Continue
            } else {
                stop()
            }
        })
    });
    Ok(complete.into_inner() == 1)
}

struct Lines<'a> {
    matcher: &'a RegexMatcher,
    list: Vec<FoundLine>,
    more: bool,
}

impl Sink for Lines<'_> {
    type Error = std::io::Error;

    fn matched(&mut self, _: &Searcher, found: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        use grep_matcher::Matcher;
        if self.list.len() >= MAX_PER_FILE {
            self.more = true;
            return Ok(false);
        }
        let Some(at) = self.matcher.find(found.bytes())? else { return Ok(true) };
        let part = |range| String::from_utf8_lossy(found.bytes().get(range).unwrap_or_default());
        let (before, text, after) =
            (part(0..at.start()), part(at.start()..at.end()), part(at.end()..found.bytes().len()));
        // The editor counts columns the way JavaScript does.
        let column = before.encode_utf16().count() as u32;
        let shown = before.trim_start();
        let skipped = shown.chars().count().saturating_sub(MAX_SHOWN / 4);
        let mut start: String = shown.chars().skip(skipped).collect();
        if skipped > 0 {
            start.insert(0, '…');
        }
        let cut =
            |text: &str| text.trim_end_matches(['\r', '\n']).chars().take(MAX_SHOWN).collect();
        self.list.push(FoundLine {
            line: found.line_number().unwrap_or(1) as u32,
            column,
            length: text.encode_utf16().count() as u32,
            before: start,
            text: cut(&text),
            after: cut(&after),
        });
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temporary;
    use std::sync::Mutex;

    fn run(root: &Path, text: &str, case: bool, word: bool, regex: bool) -> Vec<String> {
        let found = Mutex::new(Vec::new());
        let query = Query { text: text.into(), case, word, regex };
        let complete = search(root, &query, &AtomicUsize::new(0), |file| {
            let mut found = found.lock().unwrap();
            for line in file.lines {
                found.push(format!("{}:{}:{} {}", file.path, line.line, line.column, line.text));
            }
            true
        });
        assert!(complete.unwrap());
        let mut found = found.into_inner().unwrap();
        found.sort();
        found
    }

    #[test]
    fn finds_lines_and_respects_ignored_files() {
        let root = Temporary::new("search");
        root.put("src/a.rs", "fn main() {}\n// اردو Main here\n");
        root.put("b.txt", "mainly a (x)\r\n");
        root.put("secret.log", "main");
        root.put(".gitignore", "*.log\n");
        root.put("node_modules/x.js", "main");
        root.put("x.bin", b"main\0main");
        assert_eq!(
            run(&root, "main", false, false, false),
            ["b.txt:1:0 main", "src/a.rs:1:3 main", "src/a.rs:2:8 Main"]
        );
        assert_eq!(run(&root, "main", true, true, false), ["src/a.rs:1:3 main"]);
        assert_eq!(run(&root, "(x)", false, false, false), ["b.txt:1:9 (x)"]);
        assert_eq!(run(&root, r"f\w main\(", false, false, true), ["src/a.rs:1:0 fn main("]);
        let bad = Query { text: "(".into(), case: false, word: false, regex: true };
        assert!(search(&root, &bad, &AtomicUsize::new(0), |_| true).is_err());
    }

    #[test]
    fn stops_when_told_and_when_there_is_too_much() {
        let root = Temporary::new("search-limits");
        for file in 0..20 {
            root.put(&format!("{file}.txt"), "x\n".repeat(300));
        }
        let query = Query { text: "x".into(), case: false, word: false, regex: false };
        assert!(!search(&root, &query, &AtomicUsize::new(0), |_| false).unwrap());
        let lines = AtomicUsize::new(0);
        assert!(!search(&root, &query, &lines, |file| file.more).unwrap());
        assert!(lines.into_inner() < MAX_LINES + 6 * MAX_PER_FILE);
    }
}
