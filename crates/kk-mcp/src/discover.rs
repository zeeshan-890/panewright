use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::ServerSpec;

#[derive(Debug, Default)]
pub struct Discovered {
    /// Servers the pool can run, by the exact name the CLI uses.
    pub servers: HashMap<String, ServerSpec>,
    /// Local servers left to the CLI because their full configuration was not found.
    pub native: Vec<String>,
}

/// Works out how to start the local servers listed in an `mcp_status` answer.
///
/// The CLI gives exact names and commands but leaves out environment variables. Those are read
/// from its configuration files. A server whose entry is not found is never guessed at.
pub fn discover(status: &Value, files: &McpConfig, home: &Path, project: &Path) -> Discovered {
    let mut found = Discovered::default();
    for server in status.get("mcpServers").and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = server.get("name").and_then(Value::as_str) else { continue };
        if server.get("transport").and_then(Value::as_str) != Some("stdio") {
            continue;
        }
        let scope = server.get("scope").and_then(Value::as_str).unwrap_or_default();
        match spec(server, name, scope, files, home, project) {
            Some(spec) => drop(found.servers.insert(name.to_owned(), spec)),
            None => found.native.push(name.to_owned()),
        }
    }
    found
}

fn spec(
    server: &Value,
    name: &str,
    scope: &str,
    files: &McpConfig,
    home: &Path,
    project: &Path,
) -> Option<ServerSpec> {
    let config = server.get("config")?;
    let mut env = BTreeMap::new();
    if let Some(entries) = files.entry(name, scope)?.get("env").and_then(Value::as_object) {
        for (key, value) in entries {
            env.insert(key.clone(), expand(value.as_str()?, |name| std::env::var(name).ok())?);
        }
    }
    let args = match config.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(args) => args
            .as_array()?
            .iter()
            .map(|arg| arg.as_str().map(str::to_owned))
            .collect::<Option<_>>()?,
    };
    // User-wide servers run in the home folder, so that all projects share one process.
    let folder = if matches!(scope, "project" | "local") { project } else { home };
    Some(ServerSpec {
        command: config.get("command")?.as_str()?.to_owned(),
        args,
        env,
        folder: folder.to_owned(),
        owner: String::new(),
    })
}

/// The parts of the CLI's configuration that decide which MCP servers run. Two equal values mean
/// that what was learned about one project's servers also holds for the other.
#[derive(Clone, PartialEq)]
pub struct McpConfig {
    user: Value,
    local: Value,
    project: Value,
    /// Plugin name to its server entries.
    plugins: HashMap<String, Value>,
    /// Lists of servers and plugins the user turned on or off.
    switches: Vec<Value>,
}

impl McpConfig {
    pub fn read(home: &Path, project: &Path) -> Self {
        let main = read_json(&home.join(".claude.json"));
        let same_folder = |key: &str| normal(key) == normal(&project.to_string_lossy());
        let entries: Vec<&Value> = main
            .get("projects")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(key, _)| same_folder(key))
            .map(|(_, entry)| entry)
            .collect();
        let keys = ["enabledMcpjsonServers", "disabledMcpjsonServers", "disabledMcpServers"];
        let mut switches: Vec<Value> = entries
            .iter()
            .flat_map(|entry| keys.iter().filter_map(|key| entry.get(*key)))
            .filter(|list| list.as_array().is_some_and(|list| !list.is_empty()))
            .cloned()
            .collect();
        for file in [
            home.join(".claude/settings.json"),
            project.join(".claude/settings.json"),
            project.join(".claude/settings.local.json"),
        ] {
            let settings = read_json(&file);
            let keys = keys.iter().chain(&["enabledPlugins", "enableAllProjectMcpServers"]);
            switches.extend(keys.filter_map(|key| settings.get(*key)).cloned());
        }
        let local = entries
            .iter()
            .filter_map(|entry| entry.get("mcpServers"))
            .find(|servers| servers.as_object().is_some_and(|map| !map.is_empty()));
        Self {
            user: main.get("mcpServers").cloned().unwrap_or_default(),
            local: local.cloned().unwrap_or_default(),
            project: servers_in(read_json(&project.join(".mcp.json"))),
            plugins: plugin_servers(home),
            switches,
        }
    }

    fn entry(&self, name: &str, scope: &str) -> Option<&Value> {
        if let Some(rest) = name.strip_prefix("plugin:") {
            let (plugin, server) = rest.split_once(':')?;
            return self.plugins.get(plugin)?.get(server);
        }
        match scope {
            "user" => self.user.get(name),
            "local" => self.local.get(name),
            "project" => self.project.get(name),
            _ => None,
        }
    }
}

fn plugin_servers(home: &Path) -> HashMap<String, Value> {
    let installed = read_json(&home.join(".claude/plugins/installed_plugins.json"));
    let mut plugins = HashMap::new();
    for (id, copies) in installed.get("plugins").and_then(Value::as_object).into_iter().flatten() {
        let name = id.split('@').next().unwrap_or(id);
        for copy in copies.as_array().into_iter().flatten() {
            let Some(path) = copy.get("installPath").and_then(Value::as_str) else { continue };
            let path = PathBuf::from(path);
            let file = servers_in(read_json(&path.join(".mcp.json")));
            let manifest = read_json(&path.join(".claude-plugin/plugin.json"));
            let inline = manifest.get("mcpServers").filter(|value| value.is_object());
            let servers = inline.cloned().unwrap_or(file);
            if servers.as_object().is_some_and(|map| !map.is_empty()) {
                plugins.insert(name.to_owned(), servers);
            }
        }
    }
    plugins
}

/// `.mcp.json` files come with and without the outer `mcpServers` key.
fn servers_in(file: Value) -> Value {
    file.get("mcpServers").cloned().unwrap_or(file)
}

fn read_json(path: &Path) -> Value {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn normal(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// Expands `${NAME}` and `${NAME:-default}`. Returns `None` if a variable has no value.
fn expand(text: &str, lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut result = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("${") {
        let (inside, tail) = after.split_once('}')?;
        let (name, default) = match inside.split_once(":-") {
            Some((name, default)) => (name, Some(default.to_owned())),
            None => (inside, None),
        };
        result.push_str(before);
        result.push_str(&lookup(name).or(default)?);
        rest = tail;
    }
    result.push_str(rest);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn expansion() {
        let lookup = |name: &str| (name == "KEY").then(|| "v".to_owned());
        assert_eq!(expand("a${KEY}b", lookup).as_deref(), Some("avb"));
        assert_eq!(expand("${NO:-d}", lookup).as_deref(), Some("d"));
        assert_eq!(expand("${NO}", lookup), None);
        assert_eq!(expand("plain", lookup).as_deref(), Some("plain"));
    }

    #[test]
    fn env_comes_from_files_and_unknown_servers_stay_native() {
        let home = std::env::temp_dir().join(format!("kk-discover-{}", std::process::id()));
        let project = home.join("Project");
        std::fs::create_dir_all(&project).unwrap();
        let config = json!({
            "mcpServers": {"one": {"command": "x", "env": {"TOKEN": "secret"}}},
            "projects": {project.to_string_lossy().to_uppercase(): {
                "mcpServers": {"mine": {"command": "y"}}}},
        });
        std::fs::write(home.join(".claude.json"), config.to_string()).unwrap();
        let server = |name: &str, scope: &str, transport: &str| {
            json!({"name": name, "scope": scope, "transport": transport,
                   "config": {"command": "run", "args": ["-a"]}})
        };
        let status = json!({"mcpServers": [
            server("one", "user", "stdio"),
            server("mine", "local", "stdio"),
            server("plugin:p:s", "dynamic", "stdio"),
            server("web", "user", "http"),
        ]});

        let found = discover(&status, &McpConfig::read(&home, &project), &home, &project);
        std::fs::remove_dir_all(&home).unwrap();

        assert_eq!(found.servers["one"].env["TOKEN"], "secret");
        assert_eq!(found.servers["one"].folder, home);
        assert_eq!(found.servers["mine"].folder, project);
        assert_eq!(found.native, ["plugin:p:s"]);
        assert!(!found.servers.contains_key("web"));
        assert!(!format!("{:?}", found.servers["one"]).contains("secret"));
    }
}
