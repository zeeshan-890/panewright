//! Against real debuggers. Each test needs its debugger on this PC and is skipped without it.
//! `KARKHANA_TOOLS` names the folder where this app installed them. With `KARKHANA_INSTALL`, missing
//! ones are installed there.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kk_dap::Debuggers;
use kk_ipc::{Breakpoint, DebugAct, DebugAsk, DebugPhase, DebugSession, DebugValue, PauseOn};
use tokio::time::timeout;

struct Project {
    folder: PathBuf,
    all: Arc<Debuggers>,
    output: std::sync::Mutex<(HashMap<u32, u64>, String)>,
}

impl Drop for Project {
    fn drop(&mut self) {
        self.all.forget(None);
        std::thread::sleep(Duration::from_millis(500));
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn point(path: &str, line: u32) -> Breakpoint {
    Breakpoint {
        project: "p".into(),
        path: path.into(),
        line,
        enabled: true,
        condition: None,
        log: None,
        refused: false,
    }
}

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let folder = std::env::temp_dir().join(format!("kk dap {name} {}", std::process::id()));
        for (path, text) in files {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let tools =
            std::env::var_os("KARKHANA_TOOLS").map_or_else(|| folder.join("tools"), PathBuf::from);
        let all = Debuggers::new(tools, Vec::new(), PauseOn::Uncaught);
        Self { folder, all, output: std::sync::Mutex::default() }
    }

    /// Starts the open file, or a configuration. `None` if the debugger is not installed.
    async fn start(&self, config: &str, file: Option<&str>) -> Option<u32> {
        let mut configs = self.all.configs(&self.folder, file).await;
        let wanted = configs.iter().find(|one| one.id == config && one.missing.is_some());
        if let (Some(wanted), Some(_)) = (wanted, std::env::var_os("KARKHANA_INSTALL")) {
            self.all.install(wanted.kind, &self.folder).await.unwrap();
            configs = self.all.configs(&self.folder, file).await;
        }
        let found =
            configs.iter().find(|one| one.id == config).unwrap_or_else(|| panic!("{configs:?}"));
        if let Some(missing) = &found.missing {
            eprintln!("skipped, needs {missing}");
            return None;
        }
        let file = file.map(str::to_owned);
        Some(self.all.start("p", &self.folder, config, file).await.unwrap())
    }

    async fn until(&self, id: u32, fits: impl Fn(&DebugSession) -> bool) -> DebugSession {
        let mut news = self.all.news();
        let wait = async {
            loop {
                news.borrow_and_update();
                let now = self.all.sessions().into_iter().find(|session| session.id == id).unwrap();
                if fits(&now) {
                    return now;
                }
                news.changed().await.unwrap();
            }
        };
        timeout(Duration::from_secs(90), wait)
            .await
            .unwrap_or_else(|_| panic!("{:#?}\n{}", self.all.sessions(), self.output()))
    }

    /// Waits for the pause after `last`, which must be at `line`.
    async fn pause(&self, id: u32, last: u32, line: u32) -> DebugSession {
        let ended = |s: &DebugSession| s.phase == DebugPhase::Ended;
        let now = self
            .until(id, |s| ended(s) || (s.phase == DebugPhase::Paused && s.pauses > last))
            .await;
        assert_eq!(now.frames.first().map(|f| f.line), Some(line), "{now:#?}\n{}", self.output());
        now
    }

    fn output(&self) -> String {
        let mut kept = self.output.lock().unwrap();
        for (_, list, _) in self.all.outputs(&mut kept.0) {
            list.iter().for_each(|one| kept.1.push_str(&one.text));
        }
        kept.1.clone()
    }

    async fn act(&self, id: u32, act: DebugAct) {
        self.all.act(id, act).await.unwrap();
    }

    async fn values(&self, id: u32, ask: DebugAsk) -> Vec<DebugValue> {
        serde_json::from_value(self.all.ask(id, ask).await.unwrap()).unwrap()
    }

    /// The local variables of the innermost frame, with their place.
    async fn locals(&self, now: &DebugSession) -> (String, Vec<DebugValue>) {
        let scopes =
            self.values(now.id, DebugAsk::Scopes { frame: now.frames[0].id.clone() }).await;
        let place = scopes[0].inside.clone().unwrap();
        (place.clone(), self.values(now.id, DebugAsk::Inside { value: place }).await)
    }

    /// What every debugger must be able to do with a program that adds numbers.
    async fn full_round(&self, id: u32, path: &str, inner: u32, after: u32) {
        let now = self.pause(id, 0, inner).await;
        assert_eq!(now.frames[0].path.as_deref(), Some(path));
        assert!(!now.frames[0].quiet && now.reason.as_deref() == Some("breakpoint"), "{now:#?}");
        assert!(now.threads.iter().any(|thread| thread.paused));
        assert!(self.all.breakpoints().iter().all(|point| !point.refused));
        let (place, locals) = self.locals(&now).await;
        let a =
            locals.iter().find(|value| value.name == "a").unwrap_or_else(|| panic!("{locals:?}"));
        assert_eq!(a.value, "2");
        let set = DebugAsk::Set { parent: place, name: "a".into(), text: "40".into() };
        self.all.ask(id, set).await.unwrap();
        let frame = Some(now.frames[0].id.clone());
        let ask = DebugAsk::Evaluate { frame, text: "a + b".into(), show: true };
        let sum: DebugValue = serde_json::from_value(self.all.ask(id, ask).await.unwrap()).unwrap();
        assert_eq!(sum.value, "43");
        self.act(id, DebugAct::StepOut).await;
        let now = self.until(id, |s| s.phase == DebugPhase::Paused && s.pauses > now.pauses).await;
        assert!(now.frames[0].line == after || now.frames[0].line == after + 1, "{now:#?}");
        self.act(id, DebugAct::Continue).await;
        self.until(id, |s| s.phase == DebugPhase::Ended).await;
        assert!(self.output().contains("sum 43"), "{}", self.output());
    }
}

const PYTHON: &str = "\
def add(a, b):
    c = a + b
    return c

total = add(2, 3)
print('sum', total)
for n in range(5):
    twice = n * 2
";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn python() {
    let project = Project::new(
        "python",
        &[("src/main.py", PYTHON), ("bad.py", "x = 1\nraise ValueError('no good')\n")],
    );
    project.all.set_breakpoints("p", "src/main.py", vec![point("", 2)]);
    let Some(id) = project.start("file", Some("src/main.py")).await else { return };
    project.full_round(id, "src/main.py", 2, 5).await;

    // Conditions, messages instead of pauses, and changes while it is paused.
    let only = Breakpoint { condition: Some("n == 3".into()), ..point("", 8) };
    let told = Breakpoint { log: Some("n is {n}".into()), ..point("", 7) };
    project.all.set_breakpoints("p", "src/main.py", vec![only, told]);
    let id = project.start("file", Some("src/main.py")).await.unwrap();
    let now = project.pause(id, 0, 8).await;
    let n =
        DebugAsk::Evaluate { frame: Some(now.frames[0].id.clone()), text: "n".into(), show: false };
    assert_eq!(project.all.ask(id, n).await.unwrap()["value"], "3");
    assert!(project.output().contains("n is 2"), "{}", project.output());
    project.act(id, DebugAct::StepOver).await;
    let now = project.pause(id, now.pauses, 7).await;
    project.act(id, DebugAct::Restart).await;
    let next = project.all.sessions().last().unwrap().id;
    assert_ne!(next, id);
    project.pause(next, 0, 8).await;
    project.act(next, DebugAct::Stop).await;
    project.until(next, |s| s.phase == DebugPhase::Ended).await;
    drop(now);

    // An error that nobody handles.
    let id = project.start("file", Some("bad.py")).await.unwrap();
    let now = project.pause(id, 0, 2).await;
    assert!(now.note.as_deref().unwrap_or_default().contains("no good"), "{now:#?}");
    project.all.set_pause_on(PauseOn::Nothing);
    project.act(id, DebugAct::Continue).await;
    let now = project.until(id, |s| s.phase == DebugPhase::Ended).await;
    assert!(now.frames.is_empty());
    assert!(project.output().contains("ValueError"), "{}", project.output());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_program_can_be_paused_and_stopped() {
    let project = Project::new(
        "endless",
        &[("loop.py", "import time\nprint('go')\nwhile True:\n    time.sleep(0.01)\n")],
    );
    let Some(id) = project.start("file", Some("loop.py")).await else { return };
    project.until(id, |s| s.phase == DebugPhase::Running && !s.threads.is_empty()).await;
    // Before its first line, there is nothing to show.
    project.until(id, |_| project.output().contains("go")).await;
    project.act(id, DebugAct::Pause).await;
    let now = project.until(id, |s| s.phase == DebugPhase::Paused).await;
    assert!(now.frames.iter().any(|frame| frame.path.as_deref() == Some("loop.py")), "{now:#?}");
    project.act(id, DebugAct::Stop).await;
    project.until(id, |s| s.phase == DebugPhase::Ended).await;
}

const NODE: &str = "\
function add(a, b) {
  const c = a + b;
  return c;
}

const total = add(2, 3);
console.log('sum ' + total);
";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node() {
    let launch = r#"{"configurations": [{"type": "node", "request": "launch", "name": "Mine",
        "program": "${workspaceFolder}/main.js", /* why */ "args": ["x"], }]}"#;
    let package = r#"{"scripts": {"go": "node main.js"}}"#;
    let files = [("main.js", NODE), (".vscode/launch.json", launch), ("package.json", package)];
    let project = Project::new("node", &files);
    project.all.set_breakpoints("p", "main.js", vec![point("", 2)]);
    for config in ["own:0", "npm:go"] {
        let Some(id) = project.start(config, None).await else { return };
        project.full_round(id, "main.js", 2, 6).await;
    }
}

// `a` must be changed somewhere, or the compiler keeps it in a register too, where a new value set
// by a debugger is not seen.
const RUST: &str = "\
fn add(mut a: i32, b: i32) -> i32 {
    a += b;
    a
}

fn main() {
    let total = add(2, 3);
    println!(\"sum {total}\");
}
";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rust() {
    let cargo =
        "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n";
    let project = Project::new("rust", &[("src/main.rs", RUST), ("Cargo.toml", cargo)]);
    project.all.set_breakpoints("p", "src/main.rs", vec![point("", 2)]);
    let Some(id) = project.start("cargo:tiny:bin:tiny", None).await else { return };
    project.full_round(id, "src/main.rs", 2, 7).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_panic_pauses_and_a_crashed_debugger_is_named() {
    let cargo = "[package]\nname = \"bad\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n";
    let main = "fn check(left: u32) {\n    if left == 0 {\n        panic!(\"none left\");\n    }\n}\nfn main() {\n    check(0);\n}\n";
    let project = Project::new("panic", &[("src/main.rs", main), ("Cargo.toml", cargo)]);
    let Some(id) = project.start("cargo:bad:bin:bad", None).await else { return };
    let now = project.until(id, |s| s.phase != DebugPhase::Starting && s.pauses > 0).await;
    assert_eq!(now.reason.as_deref(), Some("exception"), "{now:#?}\n{}", project.output());
    assert!(now.frames.iter().any(|frame| !frame.quiet && frame.line == 3), "{now:#?}");
    // Python in a Rust program, which LLDB does not survive.
    let frame = now.frames.first().map(|frame| frame.id.clone());
    let ask = DebugAsk::Evaluate { frame, text: "box['list']".into(), show: false };
    if project.all.ask(id, ask).await.is_err() {
        let now = project.until(id, |s| s.phase == DebugPhase::Ended).await;
        assert!(now.note.is_some_and(|note| note.contains("box['list']")), "{}", project.output());
    }
}
