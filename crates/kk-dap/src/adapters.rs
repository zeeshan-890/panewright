//! Programs that do the debugging: where they are and how to get them.

use std::path::{Path, PathBuf};
use std::time::Duration;

use kk_ipc::DebugKind;
use kk_lsp::{on_path, run};

const NODE_VERSION: &str = "1.151.0";
const NODE_SUM: &str = "e106f4b93e28240a6d02587709c9b243b866f0fa4a2db3fc44d6e7f69bef27d4";
const NATIVE_VERSION: &str = "1.12.3";
const NATIVE_SUM: &str = "a916e509308dac817732f63ca604a8b93ed29cd16f38a2fa9f0b64ed58e8f51a";
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, PartialEq)]
pub struct Adapter {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub variables: Vec<(String, String)>,
    /// It listens on a port of this PC instead of using its standard input.
    pub port: bool,
}

/// The Python of a project: that of its own environment, or the usual one.
fn python(folder: &Path) -> Option<PathBuf> {
    let own = [".venv", "venv", "env"].map(|name| folder.join(name).join("Scripts/python.exe"));
    let own = own.into_iter().find(|path| path.is_file());
    // Windows has a program of this name that only opens the Store.
    own.or_else(|| on_path("python").filter(|path| !path.to_string_lossy().contains("WindowsApps")))
}

fn python_tools(tools: &Path) -> PathBuf {
    tools.join("python")
}

fn node_server(tools: &Path) -> PathBuf {
    tools.join(format!("js-debug-{NODE_VERSION}/js-debug/src/dapDebugServer.js"))
}

fn native_folder(tools: &Path) -> PathBuf {
    tools.join(format!("codelldb-{NATIVE_VERSION}"))
}

/// Finds the adapter for a kind of program, or says what would be installed.
pub async fn find(kind: DebugKind, folder: &Path, tools: &Path) -> Result<Adapter, String> {
    let plain = |program: PathBuf, args: Vec<String>, port| Adapter {
        program,
        args,
        variables: Vec::new(),
        port,
    };
    match kind {
        DebugKind::Python => {
            let python = python(folder).ok_or("Python (python.org)")?;
            let args = ["-m", "debugpy.adapter"].map(str::to_owned).to_vec();
            let test = ["-c".to_owned(), "import debugpy".to_owned()];
            let mut adapter = plain(python, args, false);
            let limit = Duration::from_secs(20);
            if run(&adapter.program, &test, tools_or(tools, folder), limit).await.is_ok() {
                return Ok(adapter);
            }
            let own = python_tools(tools);
            if !own.join("debugpy").is_dir() {
                return Err("debugpy (pip)".into());
            }
            let path = own.to_string_lossy().into_owned();
            adapter.variables.push(("PYTHONPATH".into(), path));
            Ok(adapter)
        }
        DebugKind::Node => {
            let node = on_path("node").ok_or("Node.js (nodejs.org)")?;
            let server = node_server(tools);
            if !server.is_file() {
                return Err(format!("vscode-js-debug {NODE_VERSION} (GitHub, 1 MB)"));
            }
            Ok(plain(node, vec![server.to_string_lossy().into_owned()], true))
        }
        DebugKind::Native => {
            let program = native_folder(tools).join("extension/adapter/codelldb.exe");
            if !program.is_file() {
                return Err(format!("CodeLLDB {NATIVE_VERSION} (GitHub, 51 MB)"));
            }
            let mut adapter = plain(program, Vec::new(), true);
            // Otherwise the program gets a window.
            adapter.variables.push(("LLDB_LAUNCH_INFERIORS_WITHOUT_CONSOLE".into(), "1".into()));
            Ok(adapter)
        }
    }
}

/// A folder to run a program in that no project can influence, if there is one.
fn tools_or<'a>(tools: &'a Path, folder: &'a Path) -> &'a Path {
    if tools.is_dir() { tools } else { folder }
}

/// Installs a debugger into the folder of this app. Only when the user asked for it.
pub async fn install(kind: DebugKind, folder: &Path, tools: &Path) -> Result<(), String> {
    let made = tokio::fs::create_dir_all(tools).await;
    made.map_err(|error| format!("'{}' could not be created: {error}", tools.display()))?;
    match kind {
        DebugKind::Python => {
            let python = python(folder).ok_or("Install Python from python.org first.")?;
            let target = python_tools(tools).to_string_lossy().into_owned();
            let args = ["-m", "pip", "install", "--upgrade", "--target", &target, "debugpy"];
            run(&python, &args.map(str::to_owned), tools, DOWNLOAD_LIMIT).await.map(drop)
        }
        DebugKind::Node => {
            on_path("node").ok_or("Install Node.js from nodejs.org first.")?;
            let address = format!(
                "https://github.com/microsoft/vscode-js-debug/releases/download/v{NODE_VERSION}/js-debug-dap-v{NODE_VERSION}.tar.gz"
            );
            fetch(&address, NODE_SUM, tools, &format!("js-debug-{NODE_VERSION}")).await
        }
        DebugKind::Native => {
            let address = format!(
                "https://github.com/vadimcn/codelldb/releases/download/v{NATIVE_VERSION}/codelldb-win32-x64.vsix"
            );
            fetch(&address, NATIVE_SUM, tools, &format!("codelldb-{NATIVE_VERSION}")).await
        }
    }
}

/// Downloads an archive, checks that it is the expected one, and unpacks it into `name`. Uses the
/// programs that Windows has, so that this app needs no code for it.
async fn fetch(address: &str, sum: &str, tools: &Path, name: &str) -> Result<(), String> {
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_default();
    let system = system.join("System32");
    let archive = format!("{name}.download");
    let run = async |program: &str, args: &[&str]| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        run(&system.join(program), &args, tools, DOWNLOAD_LIMIT).await
    };
    let secure = ["--proto", "=https", "--proto-redir", "=https"];
    let mut args = vec!["--fail", "--silent", "--show-error", "--location"];
    args.extend(secure);
    args.extend(["--output", &archive, address]);
    let result = async {
        run("curl.exe", &args).await?;
        let found = run("certutil.exe", &["-hashfile", &archive, "SHA256"]).await?;
        if !found.lines().any(|line| line.trim().eq_ignore_ascii_case(sum)) {
            return Err("The download is damaged or was changed. Nothing was installed.".to_owned());
        }
        // Only a complete folder gets the real name.
        let part = format!("{name}.part");
        let _ = tokio::fs::remove_dir_all(tools.join(&part)).await;
        let made = tokio::fs::create_dir_all(tools.join(&part)).await;
        made.map_err(|error| error.to_string())?;
        run("tar.exe", &["-xf", &archive, "-C", &part]).await?;
        let moved = tokio::fs::rename(tools.join(&part), tools.join(name)).await;
        moved.map_err(|error| error.to_string())
    };
    let result = result.await;
    let _ = tokio::fs::remove_file(tools.join(&archive)).await;
    result
}
