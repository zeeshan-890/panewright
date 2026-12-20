//! Against the real TypeScript server that the window's own build uses.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kk_ipc::{CodeAsk, ServerPhase, Span, Spot};
use kk_lsp::{FileProblems, Languages};
use serde_json::Value;
use tokio::time::{sleep, timeout};

const MAIN: &str = "import { area } from './shape';\n\
    const size: string = area(2, 3);\n\
    console.log(size);\n\
    ar";
const SHAPE: &str = "/** Multiplies. */\n\
    export function area(width: number, height: number) { return width * height; }\n";

struct Project {
    folder: PathBuf,
    all: Arc<Languages>,
}

impl Drop for Project {
    fn drop(&mut self) {
        self.all.forget(None);
        std::thread::sleep(Duration::from_millis(300));
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn project(name: &str) -> Option<Project> {
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
    if !tools.join("node_modules/@typescript").is_dir() {
        eprintln!("skipped: run 'npm install' in ui first");
        return None;
    }
    let folder = std::env::temp_dir().join(format!("kk lsp {name} {}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("tsconfig.json"), r#"{"compilerOptions": {"strict": true}}"#)
        .unwrap();
    std::fs::write(folder.join("main.ts"), MAIN).unwrap();
    std::fs::write(folder.join("shape.ts"), SHAPE).unwrap();
    Some(Project { folder, all: Languages::new(tools) })
}

impl Project {
    fn sync(&self, path: &str, text: &str) {
        self.all.sync("p", &self.folder, path, text.to_owned());
    }

    async fn ask(&self, ask: CodeAsk) -> Value {
        self.all.ask("p", "main.ts", ask).await.unwrap()
    }

    /// Waits until the problems of a file are as expected.
    async fn problems(&self, path: &str, fits: impl Fn(&[String]) -> bool) {
        let mut last = Vec::new();
        for _ in 0..100 {
            let (_, files) = self.all.problems_since(0);
            let file = files.into_iter().find(|file: &FileProblems| file.path == path);
            last = file
                .map(|f| f.problems.into_iter().map(|p| p.source).collect())
                .unwrap_or_default();
            if fits(&last) {
                return;
            }
            sleep(Duration::from_millis(100)).await;
        }
        panic!("the problems of {path} are {last:?}");
    }
}

fn at(line: u32, column: u32) -> Spot {
    Spot { line, column }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn everything_the_editor_asks() {
    let Some(project) = project("asks") else { return };
    project.sync("main.ts", MAIN);

    // The first question wakes the server and waits for it.
    let list = project.ask(CodeAsk::Complete { at: at(3, 2), trigger: None }).await;
    let labels: Vec<&str> =
        list["items"].as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap()).collect();
    assert_eq!(labels[0], "area", "{labels:?}");
    assert!(labels.len() <= 200);
    let index = list["items"][0]["index"].as_u64().unwrap() as u32;
    let id = list["list"].as_u64().unwrap() as u32;
    let more = project.ask(CodeAsk::More { list: id, index }).await;
    assert!(more["text"].as_str().unwrap().contains("Multiplies."), "{more}");

    project.problems("main.ts", |list| list.iter().any(|source| source.contains("2322"))).await;
    let hover = project.ask(CodeAsk::Hover { at: at(1, 22) }).await;
    assert!(hover.as_str().unwrap().contains("width: number"), "{hover}");
    let help = project.ask(CodeAsk::Call { at: at(1, 29) }).await;
    let part = help["from"].as_u64().unwrap() as usize..help["to"].as_u64().unwrap() as usize;
    assert_eq!(&help["label"].as_str().unwrap()[part], "height: number");

    let places = project.ask(CodeAsk::Definition { at: at(1, 22) }).await;
    assert_eq!(places[0]["path"], "shape.ts");
    assert!(places[0]["line"].as_str().unwrap().starts_with("export function area"), "{places}");
    let uses = project.ask(CodeAsk::References { at: at(1, 22) }).await;
    assert_eq!(uses.as_array().unwrap().len(), 3, "{uses}");
    let outside = project.ask(CodeAsk::Definition { at: at(2, 9) }).await;
    let outside = outside[0]["path"].as_str().unwrap().to_owned();
    assert!(outside.ends_with(".d.ts") && project.all.is_named(&outside), "{outside}");
    assert!(!project.all.is_named("C:/Windows/win.ini"));

    project.sync("shape.ts", SHAPE);
    let rename = CodeAsk::Rename { at: at(1, 18), name: "surface".into() };
    let edits = project.all.ask("p", "shape.ts", rename).await.unwrap();
    project.all.close("p", "shape.ts");
    let mut paths: Vec<_> = edits.as_array().unwrap().iter().map(|e| e["path"].clone()).collect();
    paths.sort_by_key(Value::to_string);
    assert_eq!(paths, ["main.ts", "shape.ts"]);
    let edits = project.ask(CodeAsk::Format { tab: 4, spaces: true }).await;
    assert_eq!(edits[0]["path"], "main.ts");

    // A missing import can be added.
    project.sync("main.ts", "area(1, 2);\n");
    project
        .problems("main.ts", |list| list.iter().all(|s| s.contains("2304")) && !list.is_empty())
        .await;
    let fixes = project.ask(CodeAsk::Fixes { span: Span { from: at(0, 1), to: at(0, 1) } }).await;
    let titles = fixes["titles"].as_array().unwrap();
    let index = titles.iter().position(|t| t.as_str().unwrap().contains("import")).unwrap() as u32;
    let list = fixes["list"].as_u64().unwrap() as u32;
    let edits = project.ask(CodeAsk::Fix { list, index }).await;
    assert!(edits[0]["edits"][0]["text"].as_str().unwrap().contains("./shape"), "{edits}");

    // Another program changes a file that is not open.
    project.sync("main.ts", MAIN);
    project.problems("main.ts", |list| list.iter().any(|source| source.contains("2322"))).await;
    let text = SHAPE.replace("width * height", "`${width * height}`");
    std::fs::write(project.folder.join("shape.ts"), text).unwrap();
    project.all.changed_on_disk("p", &["shape.ts".into()]);
    project.problems("main.ts", |list| !list.iter().any(|source| source.contains("2322"))).await;

    project.all.close("p", "main.ts");
    assert!(project.all.problems_since(0).1.is_empty());
    let missing = project.all.ask("p", "main.ts", CodeAsk::Format { tab: 4, spaces: true }).await;
    assert!(missing.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn servers_sleep_wake_and_survive_restarts() {
    let Some(project) = project("life") else { return };
    let phase = || project.all.list()[0].phase;
    let until = async |wanted: ServerPhase| {
        let wait = async {
            while phase() != wanted {
                sleep(Duration::from_millis(20)).await;
            }
        };
        timeout(Duration::from_secs(20), wait).await.unwrap_or_else(|_| panic!("not {wanted:?}"));
    };
    project.sync("main.ts", MAIN);
    until(ServerPhase::Ready).await;
    assert!(project.all.list()[0].triggers.contains(&".".to_owned()));
    project.all.restart("p", "typescript").unwrap();
    until(ServerPhase::Starting).await;
    until(ServerPhase::Ready).await;
    project.problems("main.ts", |list| !list.is_empty()).await;
    sleep(Duration::from_secs(31)).await;
    project.all.tidy(Duration::ZERO);
    until(ServerPhase::Asleep).await;
    // Problems stay visible, and a question wakes it.
    assert!(!project.all.problems_since(0).1.is_empty());
    let hover = project.ask(CodeAsk::Hover { at: at(1, 22) }).await;
    assert!(hover.as_str().unwrap().contains("width"));
    // A file of a kind without a server here says what is missing.
    project.all.sync("q", &project.folder, "x.css", "a {}".into());
    let css = || project.all.list().into_iter().find(|s| s.language == "css");
    for _ in 0..100 {
        if css().unwrap().phase == ServerPhase::Missing {
            break;
        }
        sleep(Duration::from_millis(20)).await;
    }
    assert!(css().unwrap().note.unwrap().contains("npm install"));
}
