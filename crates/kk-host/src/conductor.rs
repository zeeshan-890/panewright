//! The central session. It has tools that start and watch the sessions of other projects, each
//! in its own Claude process and folder. See ARCHITECTURE.md, "The central session".
//!
//! Starting needs the user's approval of the whole plan, one plan at a time and never for good.
//! The sessions it starts keep their own questions: nothing they ask is answered from here.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use kk_ipc::{Phase, Profile};
use kk_store::SavedPane;
use serde_json::{Value, json};

use crate::host::Host;
use crate::session::Command;

/// The name of the server, and so the first part of its tools' names.
pub const NAME: &str = "conductor";

const MAX_PROJECTS: usize = 12;
/// Sessions that one central session may have started, in all.
const MAX_LED: usize = 40;
const MAX_TASK: usize = 20_000;
const MAX_SUMMARY: usize = 800;

const INSTRUCTIONS: &str = "You are the central session of Karkhana. The user gives you several \
projects, with what to build and where. You do not write the code yourself. You start one \
separate Claude session for each project, in its own folder, and give it the task.\n\
- start_projects makes the folders (or clones a repository), opens each one as a project and \
starts a session with the task. The user approves the whole list once. Ask the user for any \
folder they did not name. Folders must be full paths.\n\
- Write each task as if for a colleague who knows nothing else: the goal, the features, and \
what done looks like.\n\
- status shows the sessions you started: what each does, whether it waits for the user, and \
the end of its last answer.\n\
- send gives a started session a follow-up message. stop interrupts its current work.\n\
The sessions you started ask the user for their own approvals. You cannot answer for them. \
When the user asks how things are going, use status.";

pub fn is_read_only(tool: &str) -> bool {
    tool.strip_prefix("mcp__conductor__") == Some("status")
}

pub fn is_start(tool: &str) -> bool {
    tool.strip_prefix("mcp__conductor__") == Some("start_projects")
}

fn tools() -> Value {
    let text = |what: &str| json!({"type": "string", "description": what});
    json!({"tools": [
        {
            "name": "start_projects",
            "description": "Makes folders (or clones repositories), opens each as a project in \
                Karkhana and starts a separate Claude session in each with a task. The user \
                approves the whole list first.",
            "inputSchema": {"type": "object", "required": ["projects"], "properties": {
                "projects": {"type": "array", "maxItems": MAX_PROJECTS, "items": {
                    "type": "object", "required": ["folder"], "properties": {
                        "name": text("A short name, for the list the user approves."),
                        "folder": text("Full path of the project folder. Made if it is missing."),
                        "clone_url": text("A repository to clone into the folder, which must not exist yet."),
                        "task": text("What the session in this project should do. Leave out to only open it."),
                        "profile": {"type": "string", "enum": ["ask", "edits", "plan"],
                            "description": "How much the session may do without asking. Default ask."},
                    }}}}}
        },
        {
            "name": "status",
            "description": "Shows every session that you started: its folder, what it does now, \
                whether it waits for the user, and the end of its last answer.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "send",
            "description": "Sends a message to a session that you started.",
            "inputSchema": {"type": "object", "required": ["session", "message"], "properties": {
                "session": text("The session id from start_projects or status."),
                "message": text("What to tell it."),
            }}
        },
        {
            "name": "stop",
            "description": "Interrupts the current work of a session that you started.",
            "inputSchema": {"type": "object", "required": ["session"], "properties": {
                "session": text("The session id from start_projects or status."),
            }}
        },
    ]})
}

/// Handles one MCP message. Returns the answer, or `None` for a notification.
pub async fn handle(host: &Arc<Host>, session: &str, message: Value) -> Option<Value> {
    let method = message.get("method")?.as_str()?;
    let id = message.get("id")?.clone();
    let result = match method {
        "initialize" => json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": NAME, "version": env!("CARGO_PKG_VERSION")},
            "instructions": INSTRUCTIONS,
        }),
        "ping" => json!({}),
        "tools/list" => tools(),
        "tools/call" => {
            let name = message.pointer("/params/name").and_then(Value::as_str).unwrap_or_default();
            let input = message.pointer("/params/arguments").unwrap_or(&Value::Null);
            match call(host, session, name, input).await {
                Ok(text) => json!({"content": [{"type": "text", "text": text}]}),
                Err(reason) => json!({"content": [{"type": "text", "text": reason}], "isError": true}),
            }
        }
        _ => {
            let error = json!({"code": -32601, "message": "unknown method"});
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": error}));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

async fn call(host: &Arc<Host>, conductor: &str, name: &str, input: &Value) -> Result<String, String> {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_owned();
    match name {
        "start_projects" => start_projects(host, conductor, input).await,
        "status" => Ok(status(host, conductor)),
        "send" => {
            let (session, message) = (text("session"), text("message"));
            led(host, conductor, &session)?;
            let command = Command::Send { text: message, images: Vec::new() };
            host.tell(&session, command).await.map(|_| "Sent.".to_owned())
        }
        "stop" => {
            let session = text("session");
            led(host, conductor, &session)?;
            host.tell(&session, Command::Interrupt).await.map(|_| "Interrupted.".to_owned())
        }
        _ => Err(format!("There is no tool '{name}'.")),
    }
}

/// Only sessions that this central session started can be told or stopped by it.
fn led(host: &Arc<Host>, conductor: &str, session: &str) -> Result<(), String> {
    let mine = host.led_by(conductor).iter().any(|pane| pane.id == session);
    mine.then_some(()).ok_or_else(|| "That is not a session you started.".into())
}

fn status(host: &Arc<Host>, conductor: &str) -> String {
    let panes = host.led_by(conductor);
    if panes.is_empty() {
        return "You have not started any sessions yet.".into();
    }
    let list: Vec<Value> = panes
        .iter()
        .map(|pane| {
            let view = host.board.read(|state| {
                state.sessions.iter().find(|session| session.id == pane.id).cloned()
            });
            let folder = host.project(&pane.project).map(|project| project.folder).unwrap_or_default();
            let Some(view) = view else {
                return json!({"session": pane.id, "folder": folder, "state": "not running"});
            };
            let state = match view.phase {
                Phase::Asleep => "asleep",
                Phase::Starting => "starting",
                Phase::Idle => "idle",
                Phase::Running => "working",
                Phase::NeedsYou => "waiting for the user",
                Phase::Background => "working in the background",
                Phase::Crashed => "crashed",
            };
            let last = view.summary.unwrap_or_default();
            json!({
                "session": pane.id,
                "folder": folder,
                "state": state,
                "doing": view.activity,
                "turns_finished": view.turns,
                "last_answer": last.chars().take(MAX_SUMMARY).collect::<String>(),
                "error": view.error,
            })
        })
        .collect();
    serde_json::to_string_pretty(&list).unwrap_or_default()
}

struct Plan {
    name: String,
    folder: PathBuf,
    clone_url: Option<String>,
    task: String,
    profile: Profile,
}

fn read_plans(input: &Value) -> Result<Vec<Plan>, String> {
    let list = input.get("projects").and_then(Value::as_array).ok_or("There are no projects.")?;
    if list.is_empty() || list.len() > MAX_PROJECTS {
        return Err(format!("Give between 1 and {MAX_PROJECTS} projects."));
    }
    let field = |item: &Value, key: &str| {
        item.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_owned()
    };
    list.iter()
        .map(|item| {
            let folder = check_folder(&field(item, "folder"))?;
            let task = field(item, "task");
            if task.chars().count() > MAX_TASK {
                return Err(format!("The task for '{}' is too long.", folder.display()));
            }
            let clone_url = Some(field(item, "clone_url")).filter(|url| !url.is_empty());
            // Only the careful profiles can be asked for. The rest is for the user to give.
            let profile = match field(item, "profile").as_str() {
                "edits" => Profile::Edits,
                "plan" => Profile::Plan,
                _ => Profile::Ask,
            };
            let name = Some(field(item, "name")).filter(|name| !name.is_empty());
            let name = name.unwrap_or_else(|| {
                folder.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            });
            Ok(Plan { name, folder, clone_url, task, profile })
        })
        .collect()
}

/// A full path to a folder that is not a drive, not a system place and not reached by `..`.
fn check_folder(text: &str) -> Result<PathBuf, String> {
    let path = Path::new(text);
    if !path.is_absolute() || path.components().any(|part| matches!(part, Component::ParentDir)) {
        return Err(format!("'{text}' is not a full folder path."));
    }
    if path.file_name().is_none() {
        return Err(format!("'{text}' is a whole drive. Name a folder in it."));
    }
    let plain = text.replace('/', "\\").to_lowercase();
    for place in ["WINDIR", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
        let Some(system) = std::env::var_os(place) else { continue };
        let system = system.to_string_lossy().replace('/', "\\").to_lowercase();
        if !system.is_empty() && plain.starts_with(&system) {
            return Err(format!("'{text}' is a system place. Choose another folder."));
        }
    }
    Ok(path.to_path_buf())
}

async fn start_projects(host: &Arc<Host>, conductor: &str, input: &Value) -> Result<String, String> {
    let plans = read_plans(input)?;
    if host.led_by(conductor).len() + plans.len() > MAX_LED {
        return Err(format!("At most {MAX_LED} sessions can be started from here."));
    }
    let mut done = Vec::new();
    for plan in plans {
        let name = plan.name.clone();
        done.push(match start_one(host, conductor, plan).await {
            Ok((project, session, how)) => {
                json!({"name": name, "project": project, "session": session, "result": how})
            }
            Err(reason) => json!({"name": name, "result": "failed", "error": reason}),
        });
    }
    serde_json::to_string_pretty(&done).map_err(|error| error.to_string())
}

async fn start_one(
    host: &Arc<Host>,
    conductor: &str,
    plan: Plan,
) -> Result<(String, String, &'static str), String> {
    let how = if let Some(address) = &plan.clone_url {
        kk_git::clone_into(address, &plan.folder).await.map_err(|error| error.to_string())?;
        "cloned and started"
    } else {
        tokio::fs::create_dir_all(&plan.folder).await.map_err(|error| error.to_string())?;
        "started"
    };
    let project = host.add_project(&plan.folder.to_string_lossy())?;
    // The user approved this plan with its folders, so they are trusted. One that was
    // trusted before keeps its own profile.
    if !host.project(&project)?.trusted {
        host.trust_with(&project, plan.profile)?;
    }
    let pane = SavedPane { project: project.clone(), led_by: Some(conductor.to_owned()), ..SavedPane::default() };
    let session = host.open_pane(pane);
    host.arrive(&session);
    if !plan.task.is_empty() {
        let command = Command::Send { text: plan.task, images: Vec::new() };
        host.tell(&session, command).await?;
    }
    Ok((project, session, how))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_must_be_full_and_ordinary() {
        assert!(check_folder("c:\\work\\shop").is_ok());
        assert!(check_folder("shop").is_err());
        assert!(check_folder("c:\\work\\..\\x").is_err());
        assert!(check_folder("c:\\").is_err());
    }

    #[test]
    fn plans_are_limited_and_the_profile_stays_careful() {
        let one = json!({"projects": [{"folder": "c:\\a\\b", "profile": "full"}]});
        assert_eq!(read_plans(&one).unwrap()[0].profile, Profile::Ask);
        let many = json!({"projects": vec![json!({"folder": "c:\\a\\b"}); MAX_PROJECTS + 1]});
        assert!(read_plans(&many).is_err());
        assert!(read_plans(&json!({"projects": []})).is_err());
    }

    #[test]
    fn only_looking_is_allowed_without_asking() {
        assert!(is_read_only("mcp__conductor__status"));
        assert!(!is_read_only("mcp__conductor__send"));
        assert!(is_start("mcp__conductor__start_projects"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plan_makes_folders_projects_and_sessions_that_only_it_can_command() {
        use crate::host::Options;
        let root = std::env::temp_dir().join(format!("kk-central-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let options = Options {
            data: root.join("data"),
            home: root.join("home"),
            // Nothing is started: there is no task, so no session wakes.
            cli: Some(root.join("no-claude.exe")),
        };
        let host = Host::start(options);
        let central = host.open_conductor().unwrap();
        assert_eq!(host.open_conductor().unwrap(), central, "one central session");

        let ask = |name: &str, arguments: Value| {
            let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": name, "arguments": arguments}});
            let (host, central) = (host.clone(), central.clone());
            async move {
                let answer = handle(&host, &central, message).await.unwrap();
                let text = answer.pointer("/result/content/0/text").and_then(Value::as_str);
                let failed = answer.pointer("/result/isError") == Some(&Value::Bool(true));
                (text.unwrap_or_default().to_owned(), failed)
            }
        };
        let listed = handle(&host, &central, json!({"id": 1, "method": "tools/list"})).await;
        assert_eq!(listed.unwrap().pointer("/result/tools").unwrap().as_array().unwrap().len(), 4);

        let shop = root.join("work").join("shop");
        let plan = json!({"projects": [{"name": "Shop", "folder": shop.to_string_lossy()}]});
        let (text, failed) = ask("start_projects", plan).await;
        assert!(!failed, "{text}");
        assert!(shop.is_dir());
        let done: Value = serde_json::from_str(&text).unwrap();
        let session = done[0]["session"].as_str().unwrap().to_owned();
        assert_eq!(host.led_by(&central).len(), 1);
        assert!(host.project(done[0]["project"].as_str().unwrap()).unwrap().trusted);
        assert_eq!(host.board.read(|state| state.arrivals.len()), 1);

        assert!(ask("status", json!({})).await.0.contains(&session));
        assert!(ask("send", json!({"session": "other", "message": "hi"})).await.1);
        let relative = json!({"projects": [{"folder": "shop"}]});
        assert!(ask("start_projects", relative).await.1);
        assert_eq!(host.led_by(&central).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
