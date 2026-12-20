//! All language servers, and what the window asks them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use kk_ipc::{
    CodeAsk, CodeEdit, CodePlace, FileEdits, Fixes, LanguageServer, ServerPhase, Span, Spot,
    Suggestions,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::time::{Instant, timeout};

use crate::asks::{self, Question, question};
use crate::client::{Answer, Ask, Client, Command, Doc, News, Shared};
use crate::known::Language;
use crate::problems::{FileProblems, Problems};
use crate::wire::{from_uri, to_uri};

/// Each can take hundreds of megabytes.
const MAX_RUNNING: usize = 3;
const MAX_DOCS: usize = 100;
const MAX_TEXT: usize = 1 << 20;
const MAX_PLACES: usize = 1000;
const MAX_PREVIEWED: usize = 200;
const MAX_OUTSIDE: usize = 2000;
const MAX_EDITED: usize = 500;
const MAX_FIXES: usize = 50;
const MAX_HOVER: usize = 20_000;
const MAX_CHANGED: usize = 500;

#[derive(Clone)]
struct Running {
    folder: PathBuf,
    language: Language,
    commands: mpsc::Sender<Command>,
    shared: Arc<Shared>,
}

/// An answer the window will ask more about. Only the last one of each kind is kept.
#[derive(Default)]
struct Kept {
    id: u32,
    items: HashMap<u32, Value>,
}

impl Kept {
    fn keep(&mut self, items: HashMap<u32, Value>) -> u32 {
        (self.id, self.items) = (self.id.wrapping_add(1), items);
        self.id
    }

    fn get(&self, id: u32, index: u32) -> Option<Value> {
        self.items.get(&index).filter(|_| self.id == id).cloned()
    }
}

pub struct Languages {
    tools: PathBuf,
    servers: Mutex<HashMap<(String, Language), Running>>,
    problems: Mutex<Problems>,
    problem_news: watch::Sender<()>,
    /// The list of servers is another one.
    pub changed: Notify,
    suggestions: Mutex<Kept>,
    fixes: Mutex<Kept>,
    /// Files outside of projects that servers pointed to. Only these can be looked at.
    outside: Mutex<HashSet<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn reply(value: impl Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Whether the user is waiting for the answer. Others simply show nothing.
fn is_wanted(ask: &CodeAsk) -> bool {
    !matches!(
        ask,
        CodeAsk::Complete { .. }
            | CodeAsk::More { .. }
            | CodeAsk::Hover { .. }
            | CodeAsk::Call { .. }
    )
}

/// The part of a word that stands before a place.
fn typed_before(text: &str, at: Spot) -> String {
    let line: Vec<u16> =
        text.split('\n').nth(at.line as usize).unwrap_or_default().encode_utf16().collect();
    let before = String::from_utf16_lossy(line.get(..at.column as usize).unwrap_or(&line));
    let is_word = |c: &char| c.is_alphanumeric() || *c == '_' || *c == '$';
    let mut word: Vec<char> = before.chars().rev().take_while(is_word).collect();
    word.reverse();
    word.into_iter().collect()
}

fn preview(line: &str) -> String {
    line.trim().chars().take(200).collect()
}

impl Languages {
    pub fn new(tools: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            tools,
            servers: Mutex::default(),
            problems: Mutex::default(),
            problem_news: watch::Sender::new(()),
            changed: Notify::new(),
            suggestions: Mutex::default(),
            fixes: Mutex::default(),
            outside: Mutex::default(),
        })
    }

    fn server(self: &Arc<Self>, project: &str, folder: &Path, language: Language) -> Running {
        let start = || {
            let (commands, receiver) = mpsc::channel(256);
            let shared = Arc::new(Shared::new());
            let (this, name) = (Arc::downgrade(self), project.to_owned());
            let client = Client {
                language,
                folder: folder.to_owned(),
                tools: self.tools.clone(),
                shared: shared.clone(),
                commands: receiver,
                tell: Box::new(move |news| hear(&this, &name, language, news)),
                waiting: Vec::new(),
            };
            tokio::spawn(client.run());
            Running { folder: folder.to_owned(), language, commands, shared }
        };
        let key = (project.to_owned(), language);
        lock(&self.servers).entry(key).or_insert_with(start).clone()
    }

    fn known(&self, project: &str, language: Language) -> Option<Running> {
        lock(&self.servers).get(&(project.to_owned(), language)).cloned()
    }

    fn all(&self) -> Vec<Running> {
        lock(&self.servers).values().cloned().collect()
    }

    // ----- what the editor does -----

    /// Tells the server of a file what is in it now. Starts the server if needed.
    pub fn sync(self: &Arc<Self>, project: &str, folder: &Path, path: &str, text: String) {
        let Some((language, id)) = Language::of(Path::new(path)) else { return };
        if text.len() > MAX_TEXT {
            return;
        }
        let server = self.server(project, folder, language);
        let uri = to_uri(&folder.join(path));
        server.shared.status().used = Instant::now();
        {
            let mut docs = server.shared.docs();
            let full = docs.len() >= MAX_DOCS;
            match docs.get_mut(&uri) {
                Some(doc) => {
                    if !doc.replace(text.into()) {
                        return;
                    }
                }
                None if full => return,
                None => drop(docs.insert(uri.clone(), Doc::new(id, text.into()))),
            }
        }
        // If it has too much to do, it looks for new texts by itself later.
        let _ = server.commands.try_send(Command::Synced(uri));
    }

    fn about(&self, project: &str, path: &str) -> Option<(Running, String)> {
        let (language, _) = Language::of(Path::new(path))?;
        let server = self.known(project, language)?;
        let uri = to_uri(&server.folder.join(path));
        Some((server, uri))
    }

    pub fn saved(&self, project: &str, path: &str) {
        let Some((server, uri)) = self.about(project, path) else { return };
        if server.shared.docs().contains_key(&uri) {
            let _ = server.commands.try_send(Command::Saved(uri));
        }
    }

    pub fn close(&self, project: &str, path: &str) {
        let Some((server, uri)) = self.about(project, path) else { return };
        if server.shared.docs().remove(&uri).is_some() {
            let _ = server.commands.try_send(Command::Closed(uri));
        }
        // Nobody asks about this file any more, so the answer would get old.
        self.set_problems(project, path, server.language, Vec::new(), true);
    }

    /// Closes all files, because the window is gone.
    pub fn close_all(&self) {
        for server in self.all() {
            let uris: Vec<String> = server.shared.docs().drain().map(|(uri, _)| uri).collect();
            for uri in uris {
                let _ = server.commands.try_send(Command::Closed(uri));
            }
        }
    }

    /// Files changed on disk, for example by Claude. Blocking.
    pub fn changed_on_disk(&self, project: &str, paths: &[String]) {
        let servers: Vec<Running> = {
            let servers = lock(&self.servers);
            servers.iter().filter(|((of, _), _)| of == project).map(|(_, s)| s.clone()).collect()
        };
        let Some(folder) = servers.first().map(|server| server.folder.clone()) else { return };
        // The protocol's numbers for created, changed and deleted.
        let kind = |path: &Path| match path.metadata() {
            Err(_) => 3,
            Ok(about) => {
                let age = about.created().ok().and_then(|time| time.elapsed().ok());
                if age.is_some_and(|age| age < Duration::from_secs(3)) { 1 } else { 2 }
            }
        };
        let files: Vec<(String, u8)> = paths
            .iter()
            .take(MAX_CHANGED)
            .map(|path| folder.join(path))
            .map(|path| (to_uri(&path), kind(&path)))
            .collect();
        for server in servers {
            let _ = server.commands.try_send(Command::Changed(files.clone()));
        }
    }

    // ----- the servers themselves -----

    pub fn list(&self) -> Vec<LanguageServer> {
        let strings = |value: Option<&Value>| -> Vec<String> {
            let list = value.and_then(Value::as_array).into_iter().flatten();
            list.filter_map(Value::as_str).take(50).map(str::to_owned).collect()
        };
        let view = |((project, language), server): (&(String, Language), &Running)| {
            let status = server.shared.status();
            let at = |path: &str| strings(status.capabilities.pointer(path));
            let mut call_triggers = at("/signatureHelpProvider/triggerCharacters");
            call_triggers.extend(at("/signatureHelpProvider/retriggerCharacters"));
            LanguageServer {
                project: project.clone(),
                language: language.name().into(),
                phase: status.phase,
                note: status.note.clone(),
                memory_mb: (status.memory >> 20) as u32,
                triggers: at("/completionProvider/triggerCharacters"),
                call_triggers,
            }
        };
        let mut list: Vec<LanguageServer> = lock(&self.servers).iter().map(view).collect();
        list.sort_by(|a, b| (&a.project, &a.language).cmp(&(&b.project, &b.language)));
        list
    }

    /// Installs a missing server. Only when the user asked for it.
    pub fn install(&self, project: &str, language: &str) -> Result<(), String> {
        self.command(project, language, Command::Install)
    }

    pub fn restart(&self, project: &str, language: &str) -> Result<(), String> {
        self.command(project, language, Command::Retry)
    }

    fn command(&self, project: &str, language: &str, command: Command) -> Result<(), String> {
        let server = Language::named(language).and_then(|language| self.known(project, language));
        let sent = server.map(|server| server.commands.try_send(command).is_ok());
        if sent == Some(true) { Ok(()) } else { Err("The language server is busy.".into()) }
    }

    /// Stops servers that were not used for `limit`, and those that are too many.
    pub fn tidy(&self, limit: Duration) {
        let mut running: Vec<(Duration, Running)> = Vec::new();
        for server in self.all() {
            let (phase, idle) = {
                let status = server.shared.status();
                (status.phase, status.used.elapsed())
            };
            if matches!(phase, ServerPhase::Ready | ServerPhase::Starting) {
                running.push((idle, server));
            }
        }
        running.sort_by_key(|(idle, _)| *idle);
        for (place, (idle, server)) in running.into_iter().enumerate() {
            // Even with little memory, one that was used just now would only start again.
            if place >= MAX_RUNNING || idle > limit.max(Duration::from_secs(30)) {
                let _ = server.commands.try_send(Command::Sleep);
            }
        }
    }

    /// Ends the servers of a project, or all.
    pub fn forget(&self, project: Option<&str>) {
        lock(&self.servers).retain(|(of, _), _| project.is_some_and(|project| project != of));
        if let Some(project) = project {
            lock(&self.problems).clear(project, None);
            self.problem_news.send_replace(());
        }
        self.changed.notify_one();
    }

    // ----- problems -----

    pub fn problem_news(&self) -> watch::Receiver<()> {
        self.problem_news.subscribe()
    }

    pub fn problems_since(&self, seen: u64) -> (u64, Vec<FileProblems>) {
        lock(&self.problems).since(seen)
    }

    fn set_problems(
        &self,
        project: &str,
        path: &str,
        language: Language,
        list: Vec<Value>,
        pulled: bool,
    ) {
        if lock(&self.problems).set((project, path), language, list, pulled) {
            self.problem_news.send_replace(());
        }
    }

    // ----- questions -----

    /// Whether a server pointed to this file outside of all projects.
    pub fn is_named(&self, path: &str) -> bool {
        lock(&self.outside).contains(&path.replace('\\', "/").to_lowercase())
    }

    pub async fn ask(&self, project: &str, path: &str, ask: CodeAsk) -> Result<Value, String> {
        let wanted = is_wanted(&ask);
        let no = |text: &str| if wanted { Err(text.to_owned()) } else { Ok(Value::Null) };
        let missing = "No language server is running for this file.";
        let Some((server, uri)) = self.about(project, path) else { return no(missing) };
        let (phase, capabilities) = {
            let mut status = server.shared.status();
            status.used = Instant::now();
            (status.phase, status.capabilities.clone())
        };
        use ServerPhase::{Failed, Installing, Missing, Ready};
        if matches!(phase, Missing | Installing | Failed) {
            return no(missing);
        }
        let able = |path: &str| {
            let able = capabilities.pointer(path);
            able.is_some_and(|able| !able.is_null() && *able != json!(false))
        };
        match ask {
            CodeAsk::More { list, index } => {
                let item = lock(&self.suggestions).get(list, index);
                let Some(item) = item else { return Ok(Value::Null) };
                if able("/completionProvider/resolveProvider") {
                    let limit = Duration::from_secs(5);
                    let full = request(&server, "completionItem/resolve", item.clone(), limit);
                    if let Ok(full) = full.await {
                        return reply(asks::more(&full.result));
                    }
                }
                return reply(asks::more(&item));
            }
            CodeAsk::Fix { list, index } => {
                let fix = lock(&self.fixes).get(list, index);
                let fix = fix.ok_or("This suggestion is old. Ask again.")?;
                let resolves = able("/codeActionProvider/resolveProvider");
                return reply(self.fix(&server, fix, resolves).await?);
            }
            _ => {}
        }
        let text = server.shared.docs().get(&uri).map(|doc| doc.text.clone());
        let Some(text) = text else { return no(missing) };
        let problems = match &ask {
            CodeAsk::Fixes { span } => lock(&self.problems).at(project, path, *span),
            _ => Vec::new(),
        };
        let Some(Question { method, needs, params, limit }) = question(&ask, &uri, problems) else {
            return Ok(Value::Null);
        };
        if phase == Ready && !able(&format!("/{needs}")) {
            return no("The language server of this file cannot do this.");
        }
        let answer = request(&server, method, params, limit).await?.result;
        match ask {
            CodeAsk::Complete { at, .. } => reply(self.suggest(answer, &typed_before(&text, at))),
            CodeAsk::Hover { .. } => {
                let text = answer.get("contents").map(asks::markdown).unwrap_or_default();
                let text: String = text.chars().take(MAX_HOVER).collect();
                if text.trim().is_empty() { Ok(Value::Null) } else { reply(text) }
            }
            CodeAsk::Call { .. } => reply(asks::call_help(&answer)),
            CodeAsk::Rename { .. } => reply(files(&server.folder, asks::changes(&answer)?)?),
            CodeAsk::Format { .. } => {
                let edits = asks::edits(&answer);
                reply([FileEdits { path: path.to_owned(), edits }])
            }
            CodeAsk::Fixes { .. } => reply(self.list_fixes(answer)),
            _ => reply(self.places(&server, asks::places(&answer)).await?),
        }
    }

    fn suggest(&self, answer: Value, typed: &str) -> Suggestions {
        let unfinished = answer.get("isIncomplete") == Some(&json!(true));
        let items = match answer {
            Value::Array(items) => items,
            Value::Object(mut answer) => match answer.remove("items") {
                Some(Value::Array(items)) => items,
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        let (shown, cut) = asks::suggestions(&items, typed);
        let wanted: HashSet<u32> = shown.iter().map(|item| item.index).collect();
        let keep = (0..).zip(items).filter(|(index, _)| wanted.contains(index)).collect();
        let list = lock(&self.suggestions).keep(keep);
        Suggestions { list, items: shown, more: cut || unfinished }
    }

    fn list_fixes(&self, answer: Value) -> Fixes {
        let Value::Array(mut list) = answer else { return Fixes::default() };
        list.retain(|fix| fix.get("disabled").is_none());
        // The preferred ones first.
        list.sort_by_key(|fix| fix.get("isPreferred") != Some(&json!(true)));
        list.truncate(MAX_FIXES);
        let title = |fix: &Value| fix.get("title").and_then(Value::as_str).map(preview);
        let titles = list.iter().map(|fix| title(fix).unwrap_or_default()).collect();
        let items = (0..).zip(list).collect();
        Fixes { list: lock(&self.fixes).keep(items), titles }
    }

    async fn fix(
        &self,
        server: &Running,
        fix: Value,
        resolves: bool,
    ) -> Result<Vec<FileEdits>, String> {
        let limit = Duration::from_secs(20);
        // A bare command has its name where others have an object.
        let is_command = fix.get("command").is_some_and(Value::is_string);
        let fix = if !is_command && fix.get("edit").is_none() && resolves {
            request(server, "codeAction/resolve", fix, limit).await?.result
        } else {
            fix
        };
        let mut all = match fix.get("edit").filter(|edit| !edit.is_null()) {
            Some(edit) => asks::changes(edit)?,
            None => Vec::new(),
        };
        let command = if is_command { Some(&fix) } else { fix.get("command") };
        if let Some(command) = command.filter(|command| command.is_object()) {
            let name = command.get("command").cloned().unwrap_or_default();
            let known = {
                let status = server.shared.status();
                let list = status.capabilities.pointer("/executeCommandProvider/commands");
                list.and_then(Value::as_array).is_some_and(|list| list.contains(&name))
            };
            if known {
                let arguments = command.get("arguments").cloned().unwrap_or_else(|| json!([]));
                let params = json!({"command": name, "arguments": arguments});
                let done = request(server, "workspace/executeCommand", params, limit).await?;
                for edit in &done.applied {
                    all.extend(asks::changes(edit)?);
                }
            } else if all.is_empty() {
                return Err("This app does not know how to do this.".into());
            }
        }
        files(&server.folder, all)
    }

    /// Finds the names and lines of places for showing them.
    async fn places(
        &self,
        server: &Running,
        mut found: Vec<(String, Span)>,
    ) -> Result<Vec<CodePlace>, String> {
        found.truncate(MAX_PLACES);
        let (folder, shared) = (server.folder.clone(), server.shared.clone());
        let look = move || {
            let mut texts: HashMap<PathBuf, Option<Arc<str>>> = HashMap::new();
            let mut outside = Vec::new();
            let mut list = Vec::with_capacity(found.len());
            for (uri, span) in found {
                let Some(full) = from_uri(&uri) else { continue };
                let path = kk_files::relative(&folder, &full).unwrap_or_else(|| {
                    outside.push(slashes(&full).to_lowercase());
                    slashes(&full)
                });
                let few = texts.len() < MAX_PREVIEWED;
                let text = texts.entry(full).or_insert_with_key(|full| {
                    let open = shared.docs().get(&to_uri(full)).map(|doc| doc.text.clone());
                    let small = || full.metadata().is_ok_and(|about| about.len() < 4 << 20);
                    let read = || std::fs::read_to_string(full).ok().map(Arc::from);
                    open.or_else(|| if few && small() { read() } else { None })
                });
                let line = text.as_ref().and_then(|text| text.lines().nth(span.from.line as usize));
                list.push(CodePlace { path, span, line: line.map(preview).unwrap_or_default() });
            }
            (list, outside)
        };
        let (list, outside) =
            tokio::task::spawn_blocking(look).await.map_err(|error| error.to_string())?;
        let mut named = lock(&self.outside);
        if named.len() + outside.len() > MAX_OUTSIDE {
            named.clear();
        }
        named.extend(outside);
        Ok(list)
    }
}

fn hear(languages: &Weak<Languages>, project: &str, language: Language, news: News) {
    let Some(languages) = languages.upgrade() else { return };
    match news {
        News::Status => {
            let server = languages.known(project, language);
            let phase = server.map(|server| server.shared.status().phase);
            if phase == Some(ServerPhase::Starting) {
                // A new process tells everything again.
                lock(&languages.problems).clear(project, Some(language));
                languages.problem_news.send_replace(());
            }
            languages.changed.notify_one();
        }
        News::Installed => {
            for server in languages.all() {
                let phase = server.shared.status().phase;
                if phase == ServerPhase::Missing {
                    let _ = server.commands.try_send(Command::Retry);
                }
            }
        }
        News::Problems { uri, list, pulled } => {
            let Some(server) = languages.known(project, language) else { return };
            let path = from_uri(&uri).and_then(|path| kk_files::relative(&server.folder, &path));
            // A late answer for a file that was closed meanwhile would stay for ever.
            let closed = pulled && !server.shared.docs().contains_key(&uri);
            if let Some(path) = path.filter(|_| !closed) {
                languages.set_problems(project, &path, language, list, pulled);
            }
        }
    }
}

async fn request(
    server: &Running,
    method: &'static str,
    params: Value,
    limit: Duration,
) -> Result<Answer, String> {
    let (reply, answer) = oneshot::channel();
    let ask = Ask { method, params, limit, reply };
    server.commands.try_send(Command::Ask(ask)).map_err(|_| "The language server is too busy.")?;
    // It may still have to start.
    let answer = timeout(limit + Duration::from_secs(90), answer).await;
    let answer = answer.map_err(|_| "The language server did not answer in time.")?;
    answer.map_err(|_| "The language server has stopped.")?
}

/// Edits by project path. Refuses to touch anything outside of the project.
fn files(folder: &Path, all: Vec<(String, Vec<CodeEdit>)>) -> Result<Vec<FileEdits>, String> {
    if all.len() > MAX_EDITED {
        return Err(format!("This would change more than {MAX_EDITED} files."));
    }
    let one = |(uri, edits): (String, Vec<CodeEdit>)| {
        let full = from_uri(&uri);
        let path = full.as_deref().and_then(|full| kk_files::relative(folder, full));
        let path = path.ok_or("This would change files outside of the project.")?;
        Ok(FileEdits { path, edits })
    };
    all.into_iter().filter(|(_, edits)| !edits.is_empty()).map(one).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn the_word_before_the_cursor() {
        let text = "let a = 1;\n  ü.foo_b(x)";
        assert_eq!(typed_before(text, Spot { line: 1, column: 9 }), "foo_b");
        assert_eq!(typed_before(text, Spot { line: 1, column: 4 }), "");
        assert_eq!(typed_before(text, Spot { line: 1, column: 999 }), "");
        assert_eq!(typed_before(text, Spot { line: 9, column: 0 }), "");
    }

    #[test]
    fn edits_outside_of_the_project_are_refused() {
        let edit = || vec![CodeEdit { span: Span::default(), text: "x".into() }];
        let folder = Path::new("C:\\work");
        let inside = files(folder, vec![("file:///c%3A/work/a/b.ts".into(), edit())]).unwrap();
        assert_eq!(inside[0].path, "a/b.ts");
        assert!(files(folder, vec![("file:///C:/other/b.ts".into(), edit())]).is_err());
    }
}
