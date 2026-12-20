use std::path::{Path, PathBuf};

use kk_ipc::Shell;

/// A program to run in a terminal.
#[derive(Debug, Clone)]
pub struct Program {
    pub name: String,
    pub path: PathBuf,
    pub args: Vec<String>,
    /// Variables to set.
    pub variables: Vec<(&'static str, &'static str)>,
    /// Shells wait for commands; any other program is work in progress as long as it runs.
    pub shell: bool,
}

/// Both shells mark the output in the usual way (OSC 133), which a terminal does not show: `D` with
/// the exit code when a command ends, `A` before the prompt and `B` after it. The window reads these
/// marks to offer help with a failed command. The prompt itself stays as the user has set it up.
const BASH_PROMPT: &str = concat!(
    r"__karkhana=$?; printf '\033]133;D;%s\007\033]133;A\007' $__karkhana; ",
    r"case $PS1 in *133\;B*) ;; *) PS1=$PS1'\[\033]133;B\007\]';; esac; (exit $__karkhana)",
);
const POWERSHELL_PROMPT: &str = concat!(
    "$global:KarkhanaPrompt=$function:prompt;function global:prompt{",
    "$ok=$?;$code=$global:LASTEXITCODE;",
    "if($ok){$end=0}elseif($code){$end=$code}else{$end=1};",
    "$esc=[string][char]27;$bell=[string][char]7;",
    "try{[Console]::Write($esc+']133;D;'+$end+$bell+$esc+']133;A'+$bell)}catch{};",
    "$shown=(&$global:KarkhanaPrompt) -join '';$global:LASTEXITCODE=$code;",
    "$shown+$esc+']133;B'+$bell}",
);

fn powershell(name: &str, path: PathBuf) -> Option<Program> {
    shell(name, path, &["-NoLogo", "-NoExit", "-Command", POWERSHELL_PROMPT])
}

fn shell(name: &str, path: PathBuf, args: &[&str]) -> Option<Program> {
    path.is_file().then(|| Program {
        name: name.into(),
        path,
        args: args.iter().map(|&argument| argument.into()).collect(),
        variables: Vec::new(),
        shell: true,
    })
}

fn variable(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_default()
}

fn git_bash(root: &Path) -> Option<Program> {
    // The program in `bin` only starts this one, which would look like a command that runs.
    let mut bash = shell("Git Bash", root.join("usr\\bin\\bash.exe"), &["--login", "-i"])?;
    bash.variables =
        vec![("MSYSTEM", "MINGW64"), ("CHERE_INVOKING", "1"), ("PROMPT_COMMAND", BASH_PROMPT)];
    Some(bash)
}

/// The shells on this PC with their ids, the best first. Looks at the disk.
pub fn shells() -> Vec<(Shell, Program)> {
    let programs = variable("ProgramFiles");
    let system = variable("SystemRoot").join("System32");
    let local = variable("LOCALAPPDATA").join("Programs");
    let on_path = || {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path).map(|folder| folder.join("pwsh.exe")).find(|p| p.is_file())
    };
    let pwsh = programs.join("PowerShell\\7\\pwsh.exe");
    let pwsh = if pwsh.is_file() { Some(pwsh) } else { on_path() };
    let windows = system.join("WindowsPowerShell\\v1.0\\powershell.exe");
    let found = [
        ("pwsh", pwsh.and_then(|path| powershell("PowerShell", path))),
        ("powershell", powershell("Windows PowerShell", windows)),
        ("cmd", shell("Command Prompt", system.join("cmd.exe"), &[])),
        ("bash", git_bash(&programs.join("Git")).or_else(|| git_bash(&local.join("Git")))),
    ];
    let found = found.into_iter().filter_map(|(id, program)| Some((id, program?)));
    found
        .map(|(id, program)| (Shell { id: id.into(), name: program.name.clone() }, program))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_always_has_shells() {
        let ids: Vec<String> = super::shells().into_iter().map(|(shell, _)| shell.id).collect();
        assert!(ids.contains(&"powershell".into()) && ids.contains(&"cmd".into()), "{ids:?}");
    }
}
