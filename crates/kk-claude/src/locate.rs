use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use kk_platform::spawn_contained;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::time::timeout;

/// Oldest CLI version the protocol was tested with.
pub const MINIMUM_VERSION: Version = Version(2, 1, 353);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// Reads the leading `1.2.3` of a text such as `2.1.353 (Claude Code)`.
    pub fn parse(text: &str) -> Option<Self> {
        let number = text.trim().split([' ', '-', '+']).next()?;
        let mut parts = number.split('.').map(|part| part.parse().ok());
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliBinary {
    pub path: PathBuf,
    pub version: Version,
}

#[derive(Debug, thiserror::Error)]
pub enum LocateError {
    #[error("Claude Code was not found. Install it, or set its path in settings.")]
    NotFound,
    #[error(
        "Claude Code {found} at {path} is too old. Version {MINIMUM_VERSION} or newer is needed."
    )]
    TooOld { found: Version, path: PathBuf },
    #[error("{0} is not a working Claude Code program")]
    NotWorking(PathBuf),
}

/// Finds the CLI. A configured path is used or rejected, never silently replaced.
pub async fn locate(configured: Option<&Path>) -> Result<CliBinary, LocateError> {
    if let Some(path) = configured {
        let version =
            version_of(path).await.ok_or_else(|| LocateError::NotWorking(path.to_owned()))?;
        return accept(CliBinary { path: path.to_owned(), version });
    }
    let mut newest: Option<CliBinary> = None;
    for path in candidates() {
        if let Some(version) = version_of(&path).await
            && newest.as_ref().is_none_or(|best| version > best.version)
        {
            newest = Some(CliBinary { path, version });
        }
    }
    accept(newest.ok_or(LocateError::NotFound)?)
}

fn accept(cli: CliBinary) -> Result<CliBinary, LocateError> {
    if cli.version < MINIMUM_VERSION {
        return Err(LocateError::TooOld { found: cli.version, path: cli.path });
    }
    Ok(cli)
}

fn candidates() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in std::env::var_os("PATH").iter().flat_map(std::env::split_paths) {
        found.push(dir.join("claude.exe"));
        // npm puts only script wrappers on PATH; the program itself is in the package.
        found.push(dir.join("node_modules/@anthropic-ai/claude-code/bin/claude.exe"));
    }
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        found.push(home.join(".local/bin/claude.exe"));
        let extensions = std::fs::read_dir(home.join(".vscode/extensions"));
        for entry in extensions.into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("anthropic.claude-code-") {
                found.push(entry.path().join("resources/native-binary/claude.exe"));
            }
        }
    }
    found.retain(|path| path.is_file());
    found.sort();
    found.dedup();
    found
}

async fn version_of(path: &Path) -> Option<Version> {
    let mut command = Command::new(path);
    command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut started = spawn_contained(&mut command).ok()?;
    let mut text = String::new();
    let output = started.child.stdout.take()?;
    let mut limited = output.take(4096);
    timeout(Duration::from_secs(20), limited.read_to_string(&mut text)).await.ok()?.ok()?;
    Version::parse(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(Version::parse("2.1.353 (Claude Code)\n"), Some(Version(2, 1, 353)));
        assert_eq!(Version::parse("2.1"), None);
        assert_eq!(Version::parse("hello"), None);
        assert!(Version(2, 1, 353) > Version(2, 1, 99));
    }
}
