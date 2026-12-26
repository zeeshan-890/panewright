//! Drives a host through its real pipe, with the fake CLI behind it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use kk_host::{Host, Options, pipe_name, serve};
use kk_ipc::{
    Act, ActionFilter, Actions, Answer, Body, Call, Frame, FromHost, GitAct, HostEvent, Image, Item,
    McpAct, Page, Phase, Profile, Prompt, Saving, Schedule, Session, State, TakenBack, ToHost, Topic, VERSION,
    read_any, read_frame, write_frame,
};
use serde_json::Value;
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

struct Setup {
    data: PathBuf,
    folder: PathBuf,
    host: JoinHandle<std::io::Result<()>>,
}

fn fake_cli() -> PathBuf {
    let test = std::env::current_exe().unwrap();
    // Cargo's folder layout differs between versions, so look in every folder above.
    let found = test.ancestors().map(|dir| dir.join("fake-claude.exe")).find(|path| path.is_file());
    found.expect("run the tests of the whole workspace, so that fake-claude.exe is built")
}

async fn begin(name: &str, fresh: bool) -> Setup {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    if fresh {
        let _ = std::fs::remove_dir_all(&root);
    }
    let (data, folder, home) = (root.join("data"), root.join("project"), root.join("home"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let host = Host::start(Options { data: data.clone(), home, cli: Some(fake_cli()) });
    let serving = data.clone();
    let host = tokio::spawn(async move { serve(host, &serving).await });
    Setup { data, folder, host }
}

/// A window without a screen.
struct Window {
    pipe: NamedPipeClient,
    next: u64,
    state: State,
    rows: BTreeMap<u64, Item>,
    /// Changed and found files, and what terminals drew.
    changed: Vec<String>,
    found: Vec<String>,
    searched: Option<bool>,
    drawn: Vec<u8>,
    repository_changed: bool,
}

impl Window {
    async fn open(setup: &Setup) -> Self {
        for _ in 0..100 {
            let token = std::fs::read_to_string(setup.data.join("host.token"));
            let pipe = ClientOptions::new().open(pipe_name(&setup.data));
            if let (Ok(token), Ok(mut pipe)) = (token, pipe) {
                let hello = ToHost::Hello { version: VERSION, token };
                write_frame(&mut pipe, &hello).await.unwrap();
                let welcome: FromHost = read_frame(&mut pipe).await.unwrap();
                assert!(matches!(welcome, FromHost::Welcome { version: VERSION }));
                return Self {
                    pipe,
                    next: 1,
                    state: State::default(),
                    rows: BTreeMap::new(),
                    changed: Vec::new(),
                    found: Vec::new(),
                    searched: None,
                    drawn: Vec::new(),
                    repository_changed: false,
                };
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("the host did not start");
    }

    async fn read(&mut self) -> Option<(u64, Result<Value, String>)> {
        let message = timeout(Duration::from_secs(20), read_any(&mut self.pipe)).await;
        let message = match message.expect("the host is silent").unwrap() {
            Frame::Message(message) => message,
            Frame::Raw(bytes) => {
                self.drawn.extend(&bytes[16..]);
                return None;
            }
        };
        match message {
            FromHost::Reply { id, result } => return Some((id, result)),
            FromHost::Event { event: HostEvent::State { state } } => self.state = *state,
            FromHost::Event { event: HostEvent::Items { reset, items, .. } } => {
                if reset {
                    self.rows.clear();
                }
                self.rows.extend(items.into_iter().map(|item| (item.seq, item)));
            }
            FromHost::Event { event: HostEvent::Files { paths, git, .. } } => {
                self.changed.extend(paths);
                self.repository_changed |= git;
            }
            FromHost::Event { event: HostEvent::Found { files, complete, .. } } => {
                self.found.extend(files.into_iter().map(|file| file.path));
                self.searched = complete;
            }
            FromHost::Event {
                event: HostEvent::Problems { .. } | HostEvent::DebugOutput { .. },
            }
            | FromHost::Welcome { .. } => {}
        }
        None
    }

    async fn call(&mut self, call: Call) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        write_frame(&mut self.pipe, &ToHost::Call { id, call }).await.unwrap();
        loop {
            if let Some((answered, result)) = self.read().await {
                assert_eq!(answered, id);
                return result;
            }
        }
    }

    async fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        for _ in 0..400 {
            if done(self) {
                return;
            }
            self.read().await;
        }
        panic!("never happened: {what}; state {:?}", self.state.sessions);
    }

    fn session(&self) -> &Session {
        &self.state.sessions[0]
    }

    fn texts(&self) -> Vec<String> {
        let text = |item: &Item| match &item.body {
            Body::User { text, .. } => format!("user: {text}"),
            Body::Text { text, done } => format!("claude: {text}{}", if *done { "" } else { "…" }),
            Body::Tool { name, output, .. } => format!("{name}: {output:?}"),
            Body::Notice { text, .. } => format!("notice: {text}"),
            Body::Thinking { .. } => "thinking".into(),
        };
        self.rows.values().map(text).collect()
    }

    async fn say(&mut self, session: &str, text: &str) {
        let call = Call::Send { session: session.into(), text: text.into(), images: Vec::new() };
        self.call(call).await.unwrap();
    }

    /// Adds and trusts the test project and opens one session on screen.
    async fn session_in(&mut self, setup: &Setup) -> (String, String) {
        let folder = setup.folder.to_string_lossy().into_owned();
        let project = self.call(Call::AddProject { folder }).await.unwrap();
        let project = project.as_str().unwrap().to_owned();
        let open = Call::OpenSession { project: project.clone(), saved: None };
        assert!(self.call(open.clone()).await.is_err(), "opened in an untrusted folder");
        self.call(Call::TrustProject { project: project.clone() }).await.unwrap();
        let session = self.call(open).await.unwrap().as_str().unwrap().to_owned();
        self.call(Call::Watch { sessions: vec![session.clone()] }).await.unwrap();
        self.until("the session", |w| !w.state.sessions.is_empty()).await;
        (project, session)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_day_with_one_session() {
    let setup = begin("day", true).await;
    let mut window = Window::open(&setup).await;
    let (_, session) = window.session_in(&setup).await;

    // A message wakes the session and is answered.
    window.say(&session, "hello there").await;
    window.until("the first answer", |w| w.session().turns == 1).await;
    let expected = ["user: hello there", "claude: You said: hello there"];
    window.until("the full text", |w| w.texts() == expected).await;
    assert_eq!(window.session().title, "hello there");
    assert_eq!(window.session().phase, Phase::Idle);

    // An approval waits for the user and is answered once.
    window.say(&session, "ask").await;
    window.until("the approval", |w| w.session().phase == Phase::NeedsYou).await;
    assert_eq!(window.session().approvals[0].tool, "Bash");
    assert!(window.session().approvals[0].can_always);
    let decide = Call::Decide {
        session: session.clone(),
        request: "r1".into(),
        answer: Answer::Allow { always: false, input: None },
    };
    window.call(decide.clone()).await.unwrap();
    assert!(window.call(decide).await.is_err(), "answered twice");
    window.until("the second answer", |w| w.session().turns == 2).await;
    window.until("the output", |w| w.texts().last().unwrap() == "Bash: Some(\"done\")").await;

    // Asleep, it has no process. The next message wakes it and nothing on screen is lost.
    window.call(Call::Sleep { session: session.clone() }).await.unwrap();
    window.until("sleep", |w| w.session().phase == Phase::Asleep).await;
    window.say(&session, "again").await;
    window.until("the third answer", |w| w.session().turns == 3).await;
    window.until("six rows", |w| w.texts().len() == 6).await;

    // A crash during work is reported, and the session can go on.
    window.say(&session, "die").await;
    window.until("the crash", |w| w.session().phase == Phase::Crashed).await;
    assert!(window.session().error.as_ref().unwrap().contains("code 9"));
    window.say(&session, "back").await;
    window.until("recovery", |w| w.session().turns == 4).await;

    // The emergency stop ends a session that does not react.
    window.say(&session, "hang").await;
    window.until("work", |w| w.session().phase == Phase::Running).await;
    window.call(Call::StopAll).await.unwrap();
    window.until("the stop", |w| w.session().phase == Phase::Asleep).await;

    let log = std::fs::read_to_string(setup.data.join("logs/actions.jsonl")).unwrap();
    assert!(log.contains("\"called\"") && log.contains("\"allowed\""));

    window.call(Call::Quit).await.ok();
    timeout(Duration::from_secs(15), setup.host).await.unwrap().unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn work_goes_on_without_a_window_and_state_survives_a_restart() {
    let setup = begin("restart", true).await;
    let mut window = Window::open(&setup).await;
    let (project, session) = window.session_in(&setup).await;
    window.call(Call::SetProfile { project, profile: Profile::Auto }).await.unwrap();
    window.call(Call::SaveLayout { layout: serde_json::json!({"a": 1}) }).await.unwrap();
    window.say(&session, "one two three four five six seven eight").await;
    drop(window);

    // A new window sees the result of work done while none was open.
    sleep(Duration::from_millis(500)).await;
    let mut window = Window::open(&setup).await;
    window.call(Call::Watch { sessions: vec![session.clone()] }).await.unwrap();
    window.until("the session", |w| !w.state.sessions.is_empty()).await;
    window.until("the answer", |w| w.session().turns == 1).await;
    window.until("rows", |w| w.texts().len() == 2).await;
    window.call(Call::SaveDraft { session: session.clone(), text: "unsent".into() }).await.unwrap();
    window.call(Call::Quit).await.ok();
    timeout(Duration::from_secs(15), setup.host).await.unwrap().unwrap().unwrap();
    drop(window);
    sleep(Duration::from_millis(300)).await;

    let setup = begin("restart", false).await;
    let mut window = Window::open(&setup).await;
    window.until("the state", |w| !w.state.sessions.is_empty()).await;
    assert_eq!(window.session().id, session);
    assert_eq!(window.session().draft, "unsent");
    assert_eq!(window.session().phase, Phase::Asleep);
    assert_eq!(window.state.projects[0].profile, Profile::Auto);
    assert_eq!(window.state.layout["a"], 1);
    setup.host.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn chrome_follows_claudes_setting_until_the_user_chooses() {
    let setup = begin("chrome", true).await;
    let home = setup.data.with_file_name("home");
    std::fs::write(home.join(".claude.json"), r#"{"claudeInChromeDefaultEnabled": true}"#).unwrap();
    let mut window = Window::open(&setup).await;
    let (_, session) = window.session_in(&setup).await;
    // The answer names the options that the process was started with.
    window.say(&session, "options").await;
    window.until("the answer", |w| w.session().turns == 1).await;
    window.until("the row", |w| w.texts().len() == 2).await;
    assert!(window.texts().last().unwrap().contains("--chrome"));
    assert!(window.session().chrome);

    window.call(Call::SetChrome { session: session.clone(), on: false }).await.unwrap();
    window.until("the end", |w| w.session().phase == Phase::Asleep).await;
    window.say(&session, "options").await;
    window.until("the answer", |w| w.session().turns == 2).await;
    window.until("the row", |w| w.texts().len() == 4).await;
    assert!(!window.texts().last().unwrap().contains("--chrome"));
    assert!(!window.session().chrome);
    setup.host.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_wait_and_can_be_taken_back() {
    let setup = begin("queue", true).await;
    let mut window = Window::open(&setup).await;
    let (_, session) = window.session_in(&setup).await;
    window.say(&session, "slow").await;
    window.until("work", |w| w.session().tasks.len() == 1).await;
    window.say(&session, "first").await;
    window.say(&session, "second").await;
    window.until("two waiting", |w| w.session().waiting.len() == 2).await;
    assert_eq!(window.texts().len(), 2, "waiting messages are not in the conversation yet");
    assert!(window.session().cache_until.is_some());

    let message = window.session().waiting[0].id.clone();
    let back = Call::TakeBack { session: session.clone(), message: message.clone() };
    assert_eq!(window.call(back.clone()).await.unwrap()["text"], "first");
    assert!(window.call(back).await.unwrap().is_null(), "taken back twice");
    let late = Call::SendNow { session: session.clone(), message };
    assert_eq!(window.call(late).await.unwrap(), false);

    // A picture comes back with its message.
    let image = Image { media_type: "image/png".into(), data: "aGk=".into() };
    let send =
        Call::Send { session: session.clone(), text: "look".into(), images: vec![image.clone()] };
    window.call(send).await.unwrap();
    window
        .until("the picture", |w| w.session().waiting.last().is_some_and(|last| last.images == 1))
        .await;
    let message = window.session().waiting.last().unwrap().id.clone();
    let taken = window.call(Call::TakeBack { session: session.clone(), message }).await.unwrap();
    let taken: TakenBack = serde_json::from_value(taken).unwrap();
    assert_eq!(taken, TakenBack { text: "look".into(), images: vec![image] });

    let message = window.session().waiting[0].id.clone();
    let now = std::time::Instant::now();
    let sent = window.call(Call::SendNow { session: session.clone(), message }).await.unwrap();
    assert_eq!(sent, true);
    window.until("both answers", |w| w.session().turns == 2).await;
    assert!(now.elapsed() < Duration::from_secs(3), "the slow step was not stopped");
    let expected = ["user: second", "claude: You said: second"];
    window.until("the rows", |w| w.texts().get(2..).is_some_and(|rows| rows == expected)).await;
    assert!(window.session().waiting.is_empty());
    assert_eq!(window.session().context, Some(25));
    setup.host.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn information_and_settings_of_a_session() {
    let setup = begin("pages", true).await;
    let mut window = Window::open(&setup).await;
    let (project, session) = window.session_in(&setup).await;
    for topic in [
        Topic::Context,
        Topic::Usage,
        Topic::Status,
        Topic::Mcp,
        Topic::Hooks,
        Topic::Permissions,
        Topic::Instructions,
        Topic::Memory,
        Topic::Styles,
        Topic::Skills,
        Topic::Agents,
        Topic::Chrome,
        Topic::Sandbox,
        Topic::Settings,
    ] {
        // The first one also wakes the session.
        let call = Call::Page { session: session.clone(), topic, search: String::new() };
        let page: Page = serde_json::from_value(window.call(call).await.unwrap()).unwrap();
        assert!(page.sections.iter().any(|section| !section.rows.is_empty()), "{topic:?}");
    }
    let act = |act| Call::Act { session: session.clone(), act };
    let sign_in = act(Act::Mcp { server: "mail".into(), what: McpAct::SignIn });
    assert_eq!(window.call(sign_in).await.unwrap()["url"], "https://example.com/sign-in");
    let wrong = act(Act::Mcp { server: "nobody".into(), what: McpAct::Enable });
    assert!(window.call(wrong).await.unwrap_err().contains("no such server"));
    window.call(act(Act::Remote { on: true })).await.unwrap();
    window.until("remote control", |w| w.session().remote.is_some()).await;
    let program = act(Act::OpenPath { path: "C:\\Windows\\notepad.exe".into() });
    assert!(window.call(program).await.is_err());

    window.until("the effort", |w| w.session().effort.as_deref() == Some("medium")).await;
    window.call(Call::SetThinking { session: session.clone(), on: false }).await.unwrap();
    window.until("no thinking", |w| !w.session().thinking).await;
    window.call(Call::Rename { session: session.clone(), title: " New ".into() }).await.unwrap();
    window.until("the name", |w| w.session().title == "New").await;

    std::fs::create_dir_all(setup.folder.join("src")).unwrap();
    std::fs::write(setup.folder.join("src/main.rs"), "").unwrap();
    let find = Call::FindFiles { project: project.clone(), text: "main".into() };
    assert_eq!(window.call(find).await.unwrap(), serde_json::json!(["src/main.rs"]));

    let path = setup.data.join("export.txt");
    let export = Call::Export { session, path: Some(path.to_string_lossy().into_owned()) };
    window.call(export).await.unwrap();
    assert!(std::fs::read_to_string(path).unwrap().contains("tour"));
    setup.host.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn going_back_to_an_earlier_message() {
    let setup = begin("rewind", true).await;
    let mut window = Window::open(&setup).await;
    let (_, session) = window.session_in(&setup).await;
    window.say(&session, "hello").await;
    window.until("the answer", |w| w.session().turns == 1).await;

    // The fake CLI saves nothing, so the saved conversation is written here.
    let folder: String = setup.folder.to_string_lossy().into_owned();
    let folder = folder.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let home = setup.data.parent().unwrap().join("home/.claude/projects").join(folder);
    std::fs::create_dir_all(&home).unwrap();
    let record = |kind: &str, id: &str, text: &str| {
        let content = serde_json::json!([{"type": "text", "text": text}]);
        let message = serde_json::json!({ "content": content });
        serde_json::json!({"type": kind, "uuid": id, "message": message}).to_string()
    };
    let lines = [
        record("user", "u1", "first question"),
        record("assistant", "a1", "first answer"),
        record("user", "u2", "second question"),
        record("assistant", "a2", "second answer"),
    ];
    let file = home.join("00000000-0000-4000-8000-000000000001.jsonl");
    std::fs::write(file, lines.join("\n") + "\n").unwrap();

    let preview = Call::PreviewRewind { session: session.clone(), message: "u2".into() };
    assert_eq!(window.call(preview).await.unwrap()["added"], 4);
    let rewind = |message: &str| Call::Rewind {
        session: session.clone(),
        message: message.into(),
        files: true,
        conversation: true,
    };
    assert!(window.call(rewind("unknown")).await.is_err());
    window.call(rewind("u2")).await.unwrap();
    let before = ["user: first question", "claude: first answer"];
    window.until("the earlier state", |w| w.texts() == before).await;

    let branch = Call::Branch { session: session.clone(), message: "u2".into() };
    let other = window.call(branch).await.unwrap().as_str().unwrap().to_owned();
    assert_ne!(other, session);
    window.until("the branch", |w| w.state.sessions.len() == 2).await;

    window.say(&session, "another way").await;
    window.until("its answer", |w| w.texts().len() == 4).await;
    window.until("idle", |w| w.session().phase == Phase::Idle).await;
    window.call(Call::Clear { session: session.clone() }).await.unwrap();
    window.until("an empty conversation", |w| w.texts().is_empty()).await;
    setup.host.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_and_second_hosts_are_refused() {
    let setup = begin("strangers", true).await;
    let window = Window::open(&setup).await;
    let mut pipe = loop {
        match ClientOptions::new().open(pipe_name(&setup.data)) {
            Ok(pipe) => break pipe,
            Err(_) => sleep(Duration::from_millis(20)).await,
        }
    };
    let hello = ToHost::Hello { version: VERSION, token: "guess".into() };
    write_frame(&mut pipe, &hello).await.unwrap();
    assert!(read_frame::<_, FromHost>(&mut pipe).await.is_err());

    let options = Options { data: setup.data.clone(), home: setup.data.clone(), cli: None };
    assert!(serve(Host::start(options), &setup.data).await.is_err(), "two hosts");
    drop(window);
    setup.host.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn files_are_edited_searched_and_reviewed() {
    let setup = begin("files", true).await;
    let mut window = Window::open(&setup).await;
    let (project, session) = window.session_in(&setup).await;
    let original: String = (0..30).map(|line| format!("line {line}\n")).collect();
    std::fs::write(setup.folder.join("demo.ts"), &original).unwrap();
    window.call(Call::WatchFiles { projects: vec![project.clone()] }).await.unwrap();

    let path = || (project.clone(), "demo.ts".to_owned());
    let read = |(project, path)| Call::ReadFile { project, path };
    let file = window.call(read(path())).await.unwrap();
    assert_eq!(file["text"], original);
    let write = |text: &str, stamp: &Value| Call::WriteFile {
        project: project.clone(),
        path: "demo.ts".into(),
        saving: Saving {
            text: text.into(),
            stamp: stamp.as_str().map(str::to_owned),
            crlf: false,
            encoding: Default::default(),
            force: false,
        },
    };
    let mine = original.replace("line 5", "my line");
    let stamp = window.call(write(&mine, &file["stamp"])).await.unwrap();
    assert!(stamp.is_string());
    assert!(window.call(write("old", &file["stamp"])).await.unwrap().is_null(), "overwritten");
    window.until("the change", |w| w.changed.contains(&"demo.ts".into())).await;

    // Claude changes one file and makes another. Both can be reviewed.
    window.say(&session, "edit").await;
    window.until("two reviews", |w| w.state.reviews.len() == 2).await;
    assert_eq!(window.state.reviews.iter().filter(|review| review.new).count(), 1);
    let before = |(project, path)| Call::ReviewBefore { project, path };
    assert_eq!(window.call(before(path())).await.unwrap()["text"], mine);
    let finish = Call::FinishReview { project: project.clone(), path: Some("demo.ts".into()) };
    window.call(finish).await.unwrap();
    assert!(window.call(before(path())).await.unwrap().is_null());

    let search = Call::Search {
        search: 1,
        projects: vec![project.clone()],
        text: "ADDED by".into(),
        case: false,
        word: false,
        regex: false,
    };
    window.call(search).await.unwrap();
    window.until("the end of the search", |w| w.searched == Some(true)).await;
    assert_eq!(window.found, ["demo.ts"]);

    let words = ["demo.ts", "./new.ts", "missing.ts", "../x"].map(str::to_owned).to_vec();
    let check = Call::CheckPaths { project: project.clone(), paths: words };
    let known = window.call(check).await.unwrap();
    assert_eq!(known, serde_json::json!(["demo.ts", "new.ts", null, null]));
    let outside = Call::ReadFile { project: project.clone(), path: "../data/host.token".into() };
    assert!(window.call(outside).await.is_err());

    // A terminal in the same project.
    let shell = Some("cmd".to_owned());
    let open = Call::OpenTerminal { project, shell, folder: None, columns: 80, rows: 25 };
    let id = window.call(open).await.unwrap().as_u64().unwrap() as u32;
    window.call(Call::ViewTerminals { terminals: vec![id], fresh: vec![id] }).await.unwrap();
    let text = "echo he^llo\r".to_owned();
    window.call(Call::WriteTerminal { terminal: id, text }).await.unwrap();
    let drew = |w: &Window| String::from_utf8_lossy(&w.drawn).contains("hello");
    window.until("the output", drew).await;
    window.until("the list", |w| w.state.terminals.len() == 1).await;
    window.call(Call::CloseTerminal { terminal: id }).await.unwrap();
    window.until("its end", |w| w.state.terminals.is_empty()).await;
    setup.host.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_are_committed_with_a_suggested_message() {
    let setup = begin("git", true).await;
    let mut window = Window::open(&setup).await;
    let folder = setup.folder.to_string_lossy().into_owned();
    let project = window.call(Call::AddProject { folder }).await.unwrap();
    let project = project.as_str().unwrap().to_owned();
    let act = |act: GitAct| Call::Git { project: project.clone(), act };
    let status = Call::GitStatus { project: project.clone() };
    assert!(window.call(status.clone()).await.is_err(), "Git ran in an untrusted folder");
    assert!(window.call(act(GitAct::Init)).await.is_err(), "Git ran in an untrusted folder");
    window.call(Call::TrustProject { project: project.clone() }).await.unwrap();
    window.call(act(GitAct::Init)).await.unwrap();
    window.call(Call::WatchFiles { projects: vec![project.clone()] }).await.unwrap();

    std::fs::write(setup.folder.join("a.txt"), "one\n").unwrap();
    window.call(act(GitAct::Stage { paths: vec!["a.txt".into()] })).await.unwrap();
    let now = window.call(status.clone()).await.unwrap();
    assert_eq!(now["files"][0]["staged"], "A", "{now}");
    let suggested = window.call(Call::SuggestMessage { project: project.clone() }).await.unwrap();
    assert_eq!(suggested, "Change 1 file(s)\n\nBecause it was needed.");
    let message = suggested.as_str().unwrap().to_owned();
    for pair in [["user.name", "T"], ["user.email", "t@example.com"]] {
        let mut git = std::process::Command::new("git");
        git.current_dir(&setup.folder).arg("config").args(pair).status().unwrap();
    }
    window.call(act(GitAct::Commit { message, all: false, amend: false })).await.unwrap();
    let now = window.call(status).await.unwrap();
    assert_eq!(now["files"].as_array().unwrap().len(), 0);
    // The window hears about it, although nothing but Git's own files changed.
    window.until("news of the repository", |w| w.repository_changed).await;
    let history = Call::GitHistory { project: project.clone(), skip: 0, path: None };
    let history = window.call(history).await.unwrap();
    assert_eq!(history[0]["subject"], "Change 1 file(s)");
    window.call(Call::Quit).await.unwrap();
    setup.host.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn copies_prompts_and_the_action_log() {
    let setup = begin("control", true).await;
    let copies = setup.folder.with_file_name("project.worktrees");
    let mut window = Window::open(&setup).await;
    let (project, session) = window.session_in(&setup).await;
    let run = |args: &[&str]| {
        let mut git = std::process::Command::new("git");
        assert!(git.current_dir(&setup.folder).args(args).status().unwrap().success());
    };
    run(&["init", "--quiet"]);
    let add = |name: &str| Call::AddWorktree { project: project.clone(), name: name.into() };
    assert!(window.call(add("early")).await.unwrap_err().contains("first commit"));
    std::fs::write(setup.folder.join("a.txt"), "one\n").unwrap();
    run(&["add", "a.txt"]);
    let who = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
    run(&[&who[..], &["commit", "--quiet", "-m", "first"]].concat());

    // A copy is a project with the same rights, on its own branch.
    let copy = window.call(add("try/this")).await.unwrap().as_str().unwrap().to_owned();
    window.until("the copy", |w| w.state.projects.len() == 2).await;
    let shown = window.state.projects[1].clone();
    assert_eq!((shown.name.as_str(), shown.trusted), ("try/this", true));
    assert_eq!(shown.parent.as_deref(), Some(project.as_str()));
    let folder = copies.join("try-this");
    assert_eq!(std::fs::canonicalize(&shown.folder).unwrap(), folder.canonicalize().unwrap());
    assert!(window.call(add("try/this")).await.is_err(), "the same name twice");
    let open = Call::OpenSession { project: copy.clone(), saved: None };
    let inside = window.call(open).await.unwrap().as_str().unwrap().to_owned();
    window.say(&inside, "hello").await;
    let own = |w: &Window, id: &str| w.state.sessions.iter().find(|s| s.id == id).cloned();
    window.until("an answer there", |w| own(w, &inside).is_some_and(|s| s.turns == 1)).await;

    // Work that is nowhere else is not deleted by accident.
    std::fs::write(folder.join("a.txt"), "two\n").unwrap();
    let remove = |force| Call::RemoveWorktree { project: copy.clone(), force };
    assert!(window.call(remove(false)).await.unwrap_err().contains("not committed"));
    assert!(window.call(remove(true)).await.is_ok());
    assert!(!folder.exists());
    window
        .until("it is gone", |w| w.state.projects.len() == 1 && w.state.sessions.len() == 1)
        .await;
    assert_eq!(std::fs::read_to_string(setup.folder.join("a.txt")).unwrap().trim(), "one");

    // A prompt runs in its own session and replaces that of its last run.
    let base = Prompt {
        name: "Morning".into(),
        text: "what is new?".into(),
        project: Some(project.clone()),
        ..Prompt::default()
    };
    let save = |prompt: Prompt| Call::SavePrompt { prompt };
    let homeless =
        Prompt { project: None, schedule: Some(Schedule::Every { minutes: 60 }), ..base.clone() };
    assert!(window.call(save(homeless)).await.is_err());
    let often = Prompt { schedule: Some(Schedule::Every { minutes: 1 }), ..base.clone() };
    assert!(window.call(save(often)).await.is_err());
    let hourly = Prompt { schedule: Some(Schedule::Every { minutes: 60 }), ..base };
    let id = window.call(save(hourly)).await.unwrap().as_str().unwrap().to_owned();
    window.until("the prompt", |w| w.state.prompts.iter().any(|p| p.next.is_some())).await;
    let run = Call::RunPrompt { prompt: id.clone() };
    let first = window.call(run.clone()).await.unwrap().as_str().unwrap().to_owned();
    window.until("its answer", |w| own(w, &first).is_some_and(|s| s.turns == 1)).await;
    assert_eq!(own(&window, &first).unwrap().title, "Morning");
    let second = window.call(run).await.unwrap().as_str().unwrap().to_owned();
    assert_ne!(first, second);
    window.until("the next answer", |w| own(w, &second).is_some_and(|s| s.turns == 1)).await;
    assert!(own(&window, &first).is_none());

    // Every tool call is in the log and can be found.
    window.say(&session, "ask").await;
    window
        .until("the approval", |w| own(w, &session).is_some_and(|s| !s.approvals.is_empty()))
        .await;
    let deny = Answer::Deny { message: String::new() };
    let decide = Call::Decide { session: session.clone(), request: "r1".into(), answer: deny };
    window.call(decide).await.unwrap();
    sleep(Duration::from_millis(300)).await;
    let mut filter = ActionFilter { project: Some(project.clone()), ..ActionFilter::default() };
    filter.tool = Some("Bash".into());
    let found = window.call(Call::ListActions { filter: filter.clone() }).await.unwrap();
    let found: Actions = serde_json::from_value(found).unwrap();
    assert!(found.list.iter().any(|action| action.outcome == "denied"), "{found:?}");
    filter.tool = Some("Nothing".into());
    let found = window.call(Call::ListActions { filter }).await.unwrap();
    assert_eq!(serde_json::from_value::<Actions>(found).unwrap(), Actions::default());

    // A time that passed while the app was closed is reported, not run.
    window.call(Call::Quit).await.unwrap();
    setup.host.await.unwrap().unwrap();
    drop(window);
    sleep(Duration::from_millis(300)).await;
    let file = setup.data.join("state.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    saved["prompts"][0]["next"] = 1_000_000.into();
    std::fs::write(&file, saved.to_string()).unwrap();
    let setup = begin("control", false).await;
    let mut window = Window::open(&setup).await;
    window
        .until("the report", |w| w.state.prompts.iter().any(|p| p.missed == Some(1_000_000)))
        .await;
    assert!(window.state.prompts[0].next.unwrap() > 1_000_000);
    assert!(window.state.sessions.iter().all(|s| s.phase == Phase::Asleep), "it ran late");
    window.call(Call::SkipPrompt { prompt: id }).await.unwrap();
    window.until("skipped", |w| w.state.prompts[0].missed.is_none()).await;
}
