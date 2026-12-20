//! What can be debugged in a project: its own `.vscode/launch.json`, and what is obvious from the
//! open file, `package.json` and `Cargo.toml`.

use std::path::{Path, PathBuf};

use kk_ipc::{DebugConfig, DebugKind};
use serde_json::{Map, Value, json};

const MAX_CONFIGS: usize = 100;
const MAX_FILE: u64 = 1 << 20;

/// A program that must be built before it can run.
#[derive(Debug, Clone, PartialEq)]
pub struct Build {
    /// Arguments for `cargo`.
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub shown: DebugConfig,
    /// `launch` or `attach`.
    pub request: String,
    /// What the debug adapter gets.
    pub body: Map<String, Value>,
    pub build: Option<Build>,
    /// Parts of the configuration that this app does not know.
    pub ignored: Vec<&'static str>,
}

/// Removes comments and commas before closing brackets, which VS Code allows.
pub fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(char) = chars.next() {
        if quoted {
            out.push(char);
            match char {
                '\\' => out.extend(chars.next()),
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match (char, chars.peek()) {
            ('/', Some('/')) => while chars.next_if(|next| *next != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for next in chars.by_ref() {
                    if last == '*' && next == '/' {
                        break;
                    }
                    last = next;
                }
            }
            (']' | '}', _) => {
                let end = out.trim_end().len();
                if out.get(..end).is_some_and(|text| text.ends_with(',')) {
                    out.truncate(end - 1);
                }
                out.push(char);
            }
            _ => {
                quoted = char == '"';
                out.push(char);
            }
        }
    }
    out
}

fn read(path: PathBuf) -> Option<String> {
    path.metadata().ok().filter(|about| about.len() <= MAX_FILE)?;
    std::fs::read_to_string(path).ok()
}

struct Around<'a> {
    folder: &'a Path,
    file: Option<PathBuf>,
}

impl Around<'_> {
    fn variable(&self, name: &str) -> Result<String, String> {
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let file = || self.file.as_deref().ok_or("Open the file to debug first.");
        let last = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned());
        if let Some(name) = name.strip_prefix("env:") {
            return Ok(std::env::var(name).unwrap_or_default());
        }
        Ok(match name {
            "workspaceFolder" | "workspaceRoot" | "cwd" => text(self.folder),
            "workspaceFolderBasename" => last(self.folder).unwrap_or_default(),
            "file" => text(file()?),
            "fileDirname" => file()?.parent().map(text).unwrap_or_default(),
            "fileBasename" => last(file()?).unwrap_or_default(),
            "fileBasenameNoExtension" => {
                file()?.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            }
            "fileExtname" => {
                let ending = file()?.extension().map(|ending| ending.to_string_lossy());
                ending.map(|ending| format!(".{ending}")).unwrap_or_default()
            }
            "relativeFile" => {
                let file = file()?;
                text(file.strip_prefix(self.folder).unwrap_or(file))
            }
            "pathSeparator" | "/" => "\\".into(),
            _ => {
                return Err(format!("The variable '${{{name}}}' in launch.json is not supported."));
            }
        })
    }

    fn fill(&self, value: &mut Value) -> Result<(), String> {
        match value {
            Value::String(text) => {
                let mut out = String::new();
                let mut rest = text.as_str();
                while let Some((before, after)) = rest.split_once("${") {
                    out.push_str(before);
                    let Some((name, after)) = after.split_once('}') else {
                        out.push_str("${");
                        rest = after;
                        break;
                    };
                    out.push_str(&self.variable(name)?);
                    rest = after;
                }
                out.push_str(rest);
                *text = out;
                Ok(())
            }
            Value::Array(list) => list.iter_mut().try_for_each(|item| self.fill(item)),
            Value::Object(map) => map.values_mut().try_for_each(|item| self.fill(item)),
            _ => Ok(()),
        }
    }
}

fn kind_of(name: &str) -> Option<DebugKind> {
    Some(match name {
        "python" | "debugpy" => DebugKind::Python,
        "node" | "pwa-node" => DebugKind::Node,
        "lldb" | "codelldb" | "cppvsdbg" | "cppdbg" => DebugKind::Native,
        _ => return None,
    })
}

fn shown(id: String, name: String, kind: DebugKind, own: bool) -> DebugConfig {
    DebugConfig { id, name, kind, own, missing: None }
}

/// The configurations in `.vscode/launch.json` that this app can run.
fn from_launch_file(folder: &Path) -> Vec<Plan> {
    let Some(text) = read(folder.join(".vscode/launch.json")) else { return Vec::new() };
    let Ok(file) = serde_json::from_str::<Value>(&plain_json(&text)) else { return Vec::new() };
    let list = file.get("configurations").and_then(Value::as_array).cloned().unwrap_or_default();
    let one = |(index, config): (usize, Value)| {
        let Value::Object(mut body) = config else { return None };
        // Settings for this system replace the general ones.
        if let Some(Value::Object(windows)) = body.remove("windows") {
            body.extend(windows);
        }
        let text = |key: &str| body.get(key).and_then(Value::as_str).map(str::to_owned);
        let kind = kind_of(&text("type")?)?;
        let name = text("name").unwrap_or_else(|| "launch.json".into());
        let request = text("request").unwrap_or_else(|| "launch".into());
        let unknown = ["preLaunchTask", "postDebugTask", "envFile", "cargo"];
        let ignored = unknown.into_iter().filter(|key| body.contains_key(*key)).collect();
        let shown = shown(format!("own:{index}"), name, kind, true);
        Some(Plan { shown, request, body, build: None, ignored })
    };
    list.into_iter().take(MAX_CONFIGS).enumerate().filter_map(one).collect()
}

fn launch(id: String, name: String, kind: DebugKind, body: Value) -> Plan {
    let body = if let Value::Object(body) = body { body } else { Map::new() };
    let shown = shown(id, name, kind, false);
    Plan { shown, request: "launch".into(), body, build: None, ignored: Vec::new() }
}

fn of_file(path: &str) -> Option<Plan> {
    let name = path.rsplit('/').next().unwrap_or(path).to_owned();
    let ending = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    let kind = match ending.as_str() {
        "py" => DebugKind::Python,
        "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" => DebugKind::Node,
        _ => return None,
    };
    Some(launch("file".into(), name, kind, json!({"program": "${file}"})))
}

fn scripts(folder: &Path) -> Vec<Plan> {
    let package = read(folder.join("package.json"));
    let package: Option<Value> = package.and_then(|text| serde_json::from_str(&text).ok());
    let scripts = package.as_ref().and_then(|p| p.get("scripts")).and_then(Value::as_object);
    let names = scripts.into_iter().flatten().map(|(name, _)| name);
    names
        .take(30)
        .map(|name| {
            let body = json!({"runtimeExecutable": "npm", "runtimeArgs": ["run", name]});
            launch(format!("npm:{name}"), format!("npm run {name}"), DebugKind::Node, body)
        })
        .collect()
}

/// The programs of a Cargo project, as `cargo metadata` lists them.
pub fn of_cargo(metadata: &Value) -> Vec<Plan> {
    let list = |value: &Value, key: &str| value.get(key).and_then(Value::as_array).cloned();
    let mut plans = Vec::new();
    for package in list(metadata, "packages").unwrap_or_default() {
        let text = |value: &Value, key: &str| {
            value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
        };
        let owner = text(&package, "name");
        for target in list(&package, "targets").unwrap_or_default() {
            let kinds = list(&target, "kind").unwrap_or_default();
            let Some(kind) = ["bin", "example"].into_iter().find(|k| kinds.contains(&json!(k)))
            else {
                continue;
            };
            let name = text(&target, "name");
            let id = format!("cargo:{owner}:{kind}:{name}");
            let mut plan = launch(id, format!("cargo run: {name}"), DebugKind::Native, json!({}));
            let args =
                ["build", "--package", &owner, &format!("--{kind}"), &name].map(str::to_owned);
            plan.build = Some(Build { args: args.to_vec() });
            plans.push(plan);
        }
    }
    plans.truncate(MAX_CONFIGS);
    plans
}

/// Everything that can be started, except what `cargo` has to tell. Blocking.
pub fn plans(folder: &Path, file: Option<&str>) -> Vec<Plan> {
    let mut all = from_launch_file(folder);
    all.extend(file.and_then(of_file));
    all.extend(scripts(folder));
    all
}

/// Replaces variables and adds what every adapter needs.
pub fn complete(plan: &mut Plan, folder: &Path, file: Option<&str>) -> Result<(), String> {
    let around = Around { folder, file: file.map(|file| folder.join(file.replace('/', "\\"))) };
    let mut body = Value::Object(std::mem::take(&mut plan.body));
    around.fill(&mut body)?;
    let Value::Object(mut body) = body else { return Err("This cannot be started.".into()) };
    let mut usual = |key: &str, value: Value| {
        body.entry(key).or_insert(value);
    };
    usual("cwd", json!(folder.to_string_lossy()));
    usual("name", json!(plan.shown.name));
    usual("request", json!(plan.request));
    match plan.shown.kind {
        DebugKind::Python => {
            // This app has no window of its own for the program.
            body.insert("console".into(), json!("internalConsole"));
            body.insert("type".into(), json!("python"));
        }
        DebugKind::Node => {
            body.insert("console".into(), json!("internalConsole"));
            body.insert("type".into(), json!("pwa-node"));
            let quiet = || json!(["<node_internals>/**"]);
            body.entry("skipFiles").or_insert_with(quiet);
        }
        DebugKind::Native => {
            body.insert("type".into(), json!("lldb"));
            body.insert("terminal".into(), json!("console"));
            body.entry("sourceLanguages").or_insert_with(|| json!(["rust", "cpp"]));
        }
    }
    plan.body = body;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn comments_and_last_commas_are_allowed() {
        let text = r#"{ // one
            "a": "http://x/*no*/", /* two
            , */ "b": [1, 2, ], "c": "\"//",
        }"#;
        let value: Value = serde_json::from_str(&plain_json(text)).unwrap();
        assert_eq!(value, json!({"a": "http://x/*no*/", "b": [1, 2], "c": "\"//"}));
    }

    #[test]
    fn variables_are_filled_in() {
        let folder = Path::new("C:\\work\\api");
        let mut plan = of_file("src/main.py").unwrap();
        plan.body.insert("args".into(), json!(["${relativeFile}", "${fileBasenameNoExtension}!"]));
        complete(&mut plan, folder, Some("src/main.py")).unwrap();
        assert_eq!(plan.body["program"], "C:\\work\\api\\src\\main.py");
        assert_eq!(plan.body["args"], json!(["src\\main.py", "main!"]));
        assert_eq!(plan.body["cwd"], "C:\\work\\api");
        let mut plan = of_file("a.js").unwrap();
        assert!(complete(&mut plan, folder, None).is_err());
        let mut plan = of_file("a.js").unwrap();
        plan.body.insert("x".into(), json!("${command:pick}"));
        assert!(complete(&mut plan, folder, Some("a.js")).unwrap_err().contains("command:pick"));
    }

    #[test]
    fn programs_of_a_cargo_project() {
        let metadata = json!({"packages": [{"name": "app", "targets": [
            {"name": "app", "kind": ["lib"]}, {"name": "tool", "kind": ["bin"]}]}]});
        let plans = of_cargo(&metadata);
        assert_eq!(plans.len(), 1);
        let args = &plans[0].build.as_ref().unwrap().args;
        assert_eq!(args.join(" "), "build --package app --bin tool");
    }
}
