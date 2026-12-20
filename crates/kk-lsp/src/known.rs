//! Which server understands which files, where it is, and how to get it.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use kk_platform::spawn_contained;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::time::timeout;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    TypeScript,
    Python,
    Go,
    C,
    Json,
    Css,
    Html,
}

/// How to start a server.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub program: PathBuf,
    pub args: Vec<String>,
}

const ALL: [Language; 8] = [
    Language::Rust,
    Language::TypeScript,
    Language::Python,
    Language::Go,
    Language::C,
    Language::Json,
    Language::Css,
    Language::Html,
];

impl Language {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::TypeScript => "typescript",
            Self::Python => "python",
            Self::Go => "go",
            Self::C => "c",
            Self::Json => "json",
            Self::Css => "css",
            Self::Html => "html",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        ALL.into_iter().find(|language| language.name() == name)
    }

    /// The language of a file and the protocol's name for it.
    pub fn of(path: &Path) -> Option<(Self, &'static str)> {
        let ending = path.extension()?.to_str()?.to_lowercase();
        Some(match ending.as_str() {
            "rs" => (Self::Rust, "rust"),
            "ts" | "mts" | "cts" => (Self::TypeScript, "typescript"),
            "tsx" => (Self::TypeScript, "typescriptreact"),
            "js" | "mjs" | "cjs" => (Self::TypeScript, "javascript"),
            "jsx" => (Self::TypeScript, "javascriptreact"),
            "py" | "pyi" => (Self::Python, "python"),
            "go" => (Self::Go, "go"),
            "c" | "h" => (Self::C, "c"),
            "cc" | "cpp" | "cxx" | "hpp" | "hh" => (Self::C, "cpp"),
            "json" => (Self::Json, "json"),
            "jsonc" => (Self::Json, "jsonc"),
            "css" => (Self::Css, "css"),
            "scss" => (Self::Css, "scss"),
            "less" => (Self::Css, "less"),
            "html" | "htm" => (Self::Html, "html"),
            _ => return None,
        })
    }

    pub fn options(self) -> Value {
        match self {
            // Getting everything ready ahead of time takes all cores for a while.
            Self::Rust => json!({"cachePriming": {"enable": false}, "numThreads": 4}),
            Self::Json | Self::Css | Self::Html => json!({"provideFormatter": true}),
            _ => Value::Null,
        }
    }

    /// Answers a server that asks for the user's settings.
    pub fn settings(self, section: &str) -> Value {
        match (self, section) {
            (Self::Rust, "rust-analyzer") => self.options(),
            (Self::Python, "python.analysis") => json!({"diagnosticMode": "openFilesOnly"}),
            (Self::Json, "json") => json!({"validate": {"enable": true}}),
            (Self::Css, "css" | "scss" | "less") => json!({"validate": true}),
            _ => Value::Null,
        }
    }
}

fn file(path: PathBuf) -> Option<PathBuf> {
    path.is_file().then_some(path)
}

/// Looks for a program the way Windows does, but never in the current folder, because a project
/// could contain a program of that name.
pub fn on_path(name: &str) -> Option<PathBuf> {
    let folders = std::env::var_os("PATH")?;
    std::env::split_paths(&folders)
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| ["exe", "cmd"].map(|ending| folder.join(name).with_extension(ending)))
        .find(|path| path.is_file())
}

fn node(script: PathBuf, args: &[&str]) -> Option<Found> {
    let script = file(script)?.to_string_lossy().into_owned();
    let args = std::iter::once(script).chain(args.iter().map(|arg| (*arg).to_owned()));
    Some(Found { program: on_path("node")?, args: args.collect() })
}

fn plain(program: PathBuf, args: &[&str]) -> Found {
    Found { program, args: args.iter().map(|arg| (*arg).to_owned()).collect() }
}

/// The major version of the TypeScript in a `node_modules` folder.
fn typescript_version(modules: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(modules.join("typescript/package.json")).ok()?;
    let package: Value = serde_json::from_str(&text).ok()?;
    package.get("version")?.as_str()?.split('.').next()?.parse().ok()
}

/// Since version 7, TypeScript is a native program with a language server inside.
fn native_typescript(modules: &Path) -> Option<Found> {
    let place = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let program = modules.join(format!("@typescript/typescript-win32-{place}/lib/tsc.exe"));
    Some(plain(file(program)?, &["--lsp", "--stdio"]))
}

/// The `node_modules` folders a project uses: its own and those above it.
fn modules(folder: &Path) -> impl Iterator<Item = PathBuf> {
    folder.ancestors().take(6).map(|folder| folder.join("node_modules")).filter(|m| m.is_dir())
}

/// Finds a server. Blocking. `tools` is where this app installs servers.
pub fn find(language: Language, folder: &Path, tools: &Path) -> Option<Found> {
    let own = tools.join("node_modules");
    let served =
        |name: &str| node(own.join("vscode-langservers-extracted/bin").join(name), &["--stdio"]);
    match language {
        // With rustup this is always there, but may say that the server is missing. See `works`.
        Language::Rust => on_path("rust-analyzer").map(|path| plain(path, &[])),
        Language::TypeScript => {
            let used = modules(folder).find_map(|m| Some((typescript_version(&m)?, m)));
            match used {
                Some((7.., modules)) => {
                    native_typescript(&modules).or_else(|| native_typescript(&own))
                }
                // An older project is checked with its own version if that is possible.
                Some((_, _)) => {
                    let script = "typescript-language-server/lib/cli.mjs";
                    let all = modules(folder).chain([own.clone()]);
                    let found = all.map(|m| m.join(script)).find_map(|s| node(s, &["--stdio"]));
                    let found = found.or_else(|| {
                        on_path("typescript-language-server").map(|p| plain(p, &["--stdio"]))
                    });
                    found.or_else(|| native_typescript(&own))
                }
                None => native_typescript(&own),
            }
        }
        Language::Python => ["basedpyright-langserver", "pyright-langserver"]
            .into_iter()
            .find_map(on_path)
            .map(|path| plain(path, &["--stdio"]))
            .or_else(|| node(own.join("pyright/langserver.index.js"), &["--stdio"])),
        Language::Go => on_path("gopls").map(|path| plain(path, &[])),
        Language::C => on_path("clangd").map(|path| plain(path, &[])),
        Language::Json => served("vscode-json-language-server"),
        Language::Css => served("vscode-css-language-server"),
        Language::Html => served("vscode-html-language-server"),
    }
}

/// A command that installs a server. Run only when the user asks for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// As the user would type it.
    pub text: String,
}

pub fn offer(language: Language, folder: &Path, tools: &Path) -> Option<Offer> {
    let npm = |packages: &[&str]| {
        // The script itself, because arguments of a batch file are read in a strange way.
        let script = on_path("node")?.with_file_name("node_modules/npm/bin/npm-cli.js");
        let mut args = vec![file(script)?.to_string_lossy().into_owned()];
        args.extend(
            ["install", "--no-audit", "--no-fund", "--ignore-scripts", "--prefix"]
                .map(str::to_owned),
        );
        args.push(tools.to_string_lossy().into_owned());
        args.extend(packages.iter().map(|package| (*package).to_owned()));
        let text = format!("npm install {}", packages.join(" "));
        Some(Offer { program: on_path("node")?, args, text })
    };
    match language {
        Language::Rust => {
            let args = ["component", "add", "rust-analyzer"].map(str::to_owned).to_vec();
            let text = "rustup component add rust-analyzer".into();
            on_path("rustup").map(|program| Offer { program, args, text })
        }
        Language::TypeScript => match modules(folder).find_map(|m| typescript_version(&m)) {
            Some(..7) => npm(&["typescript-language-server@5"]),
            _ => npm(&["typescript@7"]),
        },
        Language::Python => npm(&["pyright"]),
        Language::Json | Language::Css | Language::Html => npm(&["vscode-langservers-extracted"]),
        Language::Go | Language::C => None,
    }
}

/// Runs a program to its end. Returns what it said if it failed.
pub async fn run(
    program: &Path,
    args: &[String],
    folder: &Path,
    limit: Duration,
) -> Result<String, String> {
    let mut command = Command::new(program);
    command.args(args).current_dir(folder).stdin(Stdio::null());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut started = spawn_contained(&mut command).map_err(|error| error.to_string())?;
    let pipes = (started.child.stdout.take(), started.child.stderr.take());
    let (Some(stdout), Some(stderr)) = pipes else { return Err("no output".into()) };
    let work = async {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let (mut stdout, mut stderr) = (stdout.take(1 << 20), stderr.take(1 << 20));
        let _ = tokio::join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err));
        (started.child.wait().await, out, err)
    };
    let (status, out, err) = timeout(limit, work).await.map_err(|_| "It took too long.")?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if status.is_ok_and(|status| status.success()) {
        return Ok(text(&out));
    }
    let said = if err.is_empty() { text(&out) } else { text(&err) };
    let skip = said.chars().count().saturating_sub(1000);
    Err(said.chars().skip(skip).collect())
}

/// Whether a server that was found can really run.
pub async fn works(language: Language, found: &Found, folder: &Path) -> bool {
    if language != Language::Rust {
        return true;
    }
    let args = ["--version".to_owned()];
    run(&found.program, &args, folder, Duration::from_secs(20)).await.is_ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn languages_by_ending() {
        let of = |name: &str| Language::of(Path::new(name));
        assert_eq!(of("a/b.TSX"), Some((Language::TypeScript, "typescriptreact")));
        assert_eq!(of("x.rs"), Some((Language::Rust, "rust")));
        assert_eq!(of("Makefile"), None);
        for language in ALL {
            assert_eq!(Language::named(language.name()), Some(language));
        }
    }

    #[test]
    fn a_program_in_the_project_is_never_taken() {
        assert!(on_path("cmd").unwrap().is_absolute());
        assert_eq!(on_path("no-such-program"), None);
    }
}
