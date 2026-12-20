//! What servers found wrong, by file, so that every window can catch up.

use std::collections::HashMap;

use kk_ipc::{Problem, Span};
use serde_json::Value;

use crate::asks::{MAX_PROBLEMS, problem, read_span};
use crate::known::Language;

const MAX_FILES: usize = 2000;

/// All problems of a file. An empty list means that there are none any more.
#[derive(Debug, Clone, PartialEq)]
pub struct FileProblems {
    pub project: String,
    pub path: String,
    pub problems: Vec<Problem>,
}

struct File {
    language: Language,
    pushed: Vec<Value>,
    pulled: Vec<Value>,
    revision: u64,
}

impl File {
    fn is_empty(&self) -> bool {
        self.pushed.is_empty() && self.pulled.is_empty()
    }
}

#[derive(Default)]
pub struct Problems {
    files: HashMap<(String, String), File>,
    revision: u64,
}

impl Problems {
    /// Returns whether something changed.
    pub fn set(
        &mut self,
        (project, path): (&str, &str),
        language: Language,
        mut list: Vec<Value>,
        pulled: bool,
    ) -> bool {
        // Errors matter more than hints if not all can be kept.
        list.sort_by_key(|item| item.get("severity").and_then(Value::as_u64).unwrap_or(1));
        list.truncate(MAX_PROBLEMS);
        let key = (project.to_owned(), path.to_owned());
        if !self.files.contains_key(&key) {
            if list.is_empty() {
                return false;
            }
            if self.files.len() >= MAX_FILES {
                self.files.retain(|_, file| !file.is_empty());
            }
            if self.files.len() >= MAX_FILES {
                return false;
            }
        }
        let new = File { language, pushed: Vec::new(), pulled: Vec::new(), revision: 0 };
        let file = self.files.entry(key).or_insert(new);
        let slot = if pulled { &mut file.pulled } else { &mut file.pushed };
        if *slot == list {
            return false;
        }
        *slot = list;
        self.revision += 1;
        file.revision = self.revision;
        true
    }

    /// Forgets what one server said, or everything about a project.
    pub fn clear(&mut self, project: &str, language: Option<Language>) {
        for ((of, _), file) in &mut self.files {
            let fits = of == project && language.is_none_or(|language| language == file.language);
            if fits && !file.is_empty() {
                self.revision += 1;
                file.revision = self.revision;
                file.pushed.clear();
                file.pulled.clear();
            }
        }
    }

    /// What changed after `seen`, and what to pass next time.
    pub fn since(&self, seen: u64) -> (u64, Vec<FileProblems>) {
        let changed = self.files.iter().filter(|(_, file)| file.revision > seen);
        let list = changed.map(|((project, path), file)| FileProblems {
            project: project.clone(),
            path: path.clone(),
            problems: file.pushed.iter().chain(&file.pulled).filter_map(problem).collect(),
        });
        let news = list.filter(|file| seen > 0 || !file.problems.is_empty()).collect();
        (self.revision, news)
    }

    /// The problems that touch a part of a file, as the server wrote them.
    pub fn at(&self, project: &str, path: &str, span: Span) -> Vec<Value> {
        let file = self.files.get(&(project.to_owned(), path.to_owned()));
        let all = file.into_iter().flat_map(|file| file.pushed.iter().chain(&file.pulled));
        let touches = |item: &&Value| {
            let range = item.get("range").and_then(read_span);
            range.is_some_and(|range| range.from <= span.to && span.from <= range.to)
        };
        all.filter(touches).cloned().collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kk_ipc::Spot;
    use serde_json::json;

    fn at(line: u32) -> Value {
        json!({"message": "bad", "range":
            {"start": {"line": line, "character": 0}, "end": {"line": line, "character": 5}}})
    }

    #[test]
    fn windows_learn_only_what_is_new() {
        let mut all = Problems::default();
        let file = ("p", "a.ts");
        assert!(!all.set(file, Language::TypeScript, vec![], true));
        assert!(all.set(file, Language::TypeScript, vec![at(1)], true));
        assert!(!all.set(file, Language::TypeScript, vec![at(1)], true));
        assert!(all.set(file, Language::TypeScript, vec![at(7)], false));
        let (seen, news) = all.since(0);
        assert_eq!(news[0].problems.len(), 2);
        assert_eq!(all.since(seen).1, []);
        let spot = Spot { line: 7, column: 2 };
        assert_eq!(all.at("p", "a.ts", Span { from: spot, to: spot }), [at(7)]);
        all.clear("p", Some(Language::Rust));
        assert_eq!(all.since(seen).1, []);
        all.clear("p", None);
        assert!(all.since(seen).1[0].problems.is_empty());
        // A new window is not told about files without problems.
        assert_eq!(all.since(0).1, []);
    }
}
