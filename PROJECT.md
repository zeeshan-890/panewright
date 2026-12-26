# Karkhana: project definition

Karkhana (Urdu: workshop) is a working name. It can change, but the product name and logo must not use "Claude" or "Claude Code", which Anthropic restricts.

Karkhana is a Windows desktop app, written in Rust, that runs many Claude Code projects side by side in one window. Each pane has its own folder, Claude session, terminal, files and git view. It replaces running one VS Code window per project.

Read next: [FEATURES.md](FEATURES.md) (what it does), [ARCHITECTURE.md](ARCHITECTURE.md) (how it is built), [PROTOCOL.md](PROTOCOL.md) (how it talks to the CLI).

## 1. The problem

The user keeps up to ten VS Code windows open, one per project, only to use the Claude Code extension in each. That costs memory, and it costs attention: every window must be checked to learn which session is working, finished or waiting for an approval.

### Measured on the user's PC, 2026-12-19

| Item | Value |
|---|---|
| Machine | Windows 11 Pro, 8 logical CPUs, 15.9 GB RAM, Intel UHD 620 graphics |
| VS Code, 19 processes | 3,220 MB private memory |
| Three Claude sessions, the CLI processes alone | 702 MB (172, 335 and 195 MB) |
| The same three sessions, their child processes | 1,658 MB (293, 434 and 931 MB) |
| Saved session transcripts | 439 files, 2.9 GB, largest 1.1 GB |
| Free disk on C:, the only drive | 9.9 GB |

**Replacing VS Code fixes only part of the problem.** Every Claude session also starts its own copy of every local MCP server. That duplication used more memory than the Claude processes themselves.

### The fix, tested against the real CLI

A fresh session in this folder, idle, with the user's real configuration:

| Setup | CLI | Children | Total |
|---|---|---|---|
| As the VS Code extension runs it | 170 MB | 722 MB (28 processes) | **892 MB** |
| Host serves the local MCP servers | 166 MB | 1 MB (1 process) | **167 MB** |

All three claude.ai connectors stayed connected in the second setup. The mechanism is in [PROTOCOL.md §6](PROTOCOL.md#6-host-served-mcp-servers). The shared servers still use memory, but once for the whole app instead of once per session. The test used stand-in servers, so forwarding real tool calls through the pool is still to be built and tested.

## 2. Goals

1. One window, any number of projects, split panes in any arrangement.
2. Everything the Claude Code VS Code extension offers, with the same kind of clean chat view.
3. One place that shows what every session is doing and which ones need the user.
4. Much lower memory use than today, within the budgets in section 5.
5. No lost work: a crash in any one part must not take down the others.
6. Enough of an editor (files, code, search, git, language servers, debugger) that VS Code is not needed for daily work.

## 3. Non-goals

- **Running VS Code extensions.** They need VS Code's Node.js extension host, which is a large part of the memory we want to remove. Karkhana has no extension system of its own either (decided 2026-12-20). It can import VS Code colour themes and snippets. Language support comes from the same language servers VS Code uses.
- **Reimplementing Claude Code.** The official, unmodified CLI does all agent work.
- **macOS and Linux.** Windows 11 only. Platform code stays behind one crate so this can change.
- **Reading or storing Claude credentials.** Sign-in always happens through the CLI.

## 4. Decisions

| # | Decision | Why | Rejected |
|---|---|---|---|
| D1 | Rust backend with Tauri 2 and **one** WebView2 for the whole window | Urdu needs correct right-to-left text mixed with English and code. Chat needs markdown, diagrams and images. WebView2 is already part of Windows 11. | **GPUI** (native, probably lighter): we found no evidence of right-to-left support or a settled Windows release. **egui**: weak text shaping. **Electron**: ships its own Chromium and Node. |
| D2 | Drive `claude.exe` in stream-json mode, as the extension does | Gives structured messages, approvals, usage and rewind. Verified. | Scraping the terminal UI: fragile |
| D3 | Separate UI and host processes | A UI crash must not stop running sessions | Single process |
| D4 | Share MCP servers between sessions | Largest single saving: 892 to 167 MB per session | Leaving it to the CLI |
| D5 | Hibernate idle sessions and resume on demand | An idle session holds about 167 MB or more; a hibernated one holds none | Keeping every session alive |
| D6 | The CLI's transcript files are the only copy of conversations | 2.9 GB already exists; duplicating it would fill the disk | Copying messages to a database |
| D7 | CodeMirror 6 and xterm.js | Light, mature, can be unloaded per pane | Monaco: heavier |
| D8 | Call `git.exe` | Same behaviour, hooks and credentials as the user's own git | libgit2 |

D1 gives up some memory. A native interface would probably be smaller, but the exact difference was not measured. Since the Claude processes and MCP servers dominate, D4 and D5 save far more than D1 costs.

## 5. Budgets

Every number is a release requirement, measured as private memory on the user's PC. These are targets; nothing is built yet.

| Budget | Limit |
|---|---|
| UI process plus all WebView2 processes, 4 visible panes | 450 MB |
| Host process, 10 projects open | 60 MB |
| Each idle live session, MCP servers pooled | 200 MB |
| Each hibernated session | 0 processes, under 100 KB in the host |
| App total: 10 projects, 3 live idle sessions, no pooled server running | 1.2 GB |
| App start to usable window | 1.5 s |
| Waking a hibernated session of normal size | 3 s |
| Keypress to character on screen | 50 ms at the 95th percentile, with 4 sessions streaming |
| CPU with every session idle | under 1% |
| Installed size, excluding WebView2 and `claude.exe` | 60 MB |
| App data (index, logs, caches) | 300 MB, enforced by cleanup |

For comparison, VS Code plus three sessions measured 5.6 GB. Those sessions had been in use, so they are not an exact match for the idle figures above.

## 6. Build plan

The whole app is built as **one release**, not as a series of smaller versions. The order below only reflects what depends on what. A package is finished when its acceptance checks in FEATURES.md pass.

| Order | Package | Contents |
|---|---|---|
| 0 | Preflight | Toolchain, workspace, lint and test setup, recorded protocol fixtures |
| 1 | Foundation | `kk-platform`, `kk-proto`, `kk-store`, named pipe, crash handling |
| 2 | Sessions | `kk-claude`: spawn, protocol, approvals, hibernate and resume |
| 3 | MCP pool | `kk-mcp`: shared servers, lazy start, routing |
| 4 | Workspace tools | `kk-term`, `kk-files`, `kk-git` |
| 5 | Interface | Panes, chat, dashboard, approvals, editor, terminal, git, settings |
| 6 | Code intelligence | `kk-lsp`, `kk-dap` |
| 7 | Voice, desktop control | Dictation, speech, voice commands, the built-in desktop MCP server |
| 8 | Hardening | Budget runs, fault injection, 24-hour soak, installer |

### Build status, 2026-12-20

| Package | State |
|---|---|
| 0 Preflight | Done, except recorded fixtures of real sessions |
| 1 Foundation | Done: processes, pipe, state file, action log, window, reconnecting. Crash dumps still to do |
| 2 Sessions | Done: start, resume, history, approvals, queue, hibernation, memory governor, emergency stop |
| 3 MCP pool | Done: sharing, lazy start, cache, crash limits, discovery and a sharing level per server |
| Window | Done: panes with a row of tabs per project, chat, approvals, questions, plans, command palette, notifications, themes, English only. Message box: `+` and `/` menus, `@` files, attachments, queue, model, effort, thinking and fast mode, context meter, cache time, background tasks, rewind, branch, rename, export, dictation and voice mode, and views for MCP, plugins, skills, hooks, memory, permissions, agents, usage and settings. Also action log, saved and scheduled prompts, workspaces, copies (git worktrees) and sending to several projects |
| Terminal | Done: several per project, split, PowerShell, cmd and Git Bash, links and file paths, dev server address, output to Claude |
| Files and editor | Done: tree, search in all projects, open by name, editor, conflicts, unsaved text kept, review of Claude's edits part by part |
| Git | Done: changes, staging by part, commit, branches, stashes, history, conflicts, comparisons as tabs, commit messages by Claude. Pull requests are not tested against GitHub |
| Language servers | Done and tested with TypeScript, Python (pyright) and Rust (rust-analyzer). Can be switched off per project |
| Debugger | Done and tested with Python, Node and Rust: breakpoints with conditions and messages, stepping, values, watch, calls, console, errors and Rust panics, errors to Claude. Attaching to a running program is not tested |
| "Fix with Claude" | Done for problems in files, in the debugger, and for failed commands in PowerShell and Git Bash. The Command Prompt cannot report how a command ended |
| Desktop control | Done: one session at a time, pauses when the user touches mouse or keyboard. Tested with the stand-in CLI: screenshots, the bar, refusals. A real click in another program, the pause by a real hand and use by real Claude are not tested |
| Keyboard shortcuts, full command palette, menu bar | Done and tested in the app: changing keys, conflicts, the editor's commands, the menus and the buttons beside them |
| Voice | Dictation in the message box is tested up to the recognizer: on this PC Windows refuses it because online speech recognition is off, and the box says so. Words from a stand-in are written correctly. Dictating real speech, and saying a voice command aloud, are not tested |
| Theme and snippet import (X3) | The reading of the files is written; choosing and using them is not |
| Hardening | Not started |

Editor and terminal, release build: a folder with 50,000 files opens in 0.6 s and scrolls at 60 frames per second; a 1 MB file opens in about 0.11 s. The first time, Windows' antivirus adds 0.3 s for a file that it has not checked yet, as it does for any unsigned program. The executable grew from 14.4 to 18.9 MB (xterm.js, CodeMirror, search and watching).
Release build of 2026-12-21, after the new interface, with the stand-in CLI (so without the memory of `claude.exe` itself): start to a usable window 1.2 to 1.5 s (three launches); private memory of window, WebView2 and host about 110 to 135 MB with one conversation, 212 MB with an editor, a terminal and the TypeScript server (52 MB) open; 22.8 MB executable. Editor code now loads only when a file is opened, which cut the start-up script from 680 to 428 KB.
Earlier, on a release build with one real session: 190 MB for the window including WebView2, 8 MB for the host, 12.6 MB executable. Emergency stop of a session that ignores the request: 3.0 to 3.1 s.
Measured with the real CLI and all six of the user's local MCP servers: three idle sessions used 510 MB in total. The shared servers added 722 MB when running and nothing when the tool lists were cached. One session without the pool used 907 MB.

## 7. Preflight

Items 1 to 4 were completed on 2026-12-19. The list stays as a reference for another PC.

1. **Free disk space.** 9.9 GB was not enough. Estimates: Microsoft C++ build tools 2 to 5 GB, Rust about 1 GB, build output 5 to 8 GB. Free at least 20 GB. One saved transcript alone is 1.1 GB; whether to delete it is the user's choice.
2. **Rust toolchain.** Stable `x86_64-pc-windows-msvc`, minimal profile plus `clippy` and `rustfmt`.
3. **Microsoft C++ build tools.** Only the x64 compiler and the Windows 11 SDK are needed. If space stays tight, `x86_64-pc-windows-gnu` can use the WinLibs compiler that is already installed, but Tauri recommends MSVC.
4. **Git repository.**

Already present: Node.js 24, Git 2.55, WebView2 159, Claude CLI 2.1.325 (npm) and 2.1.353 (bundled with the VS Code extension).

## 8. Risks

| Risk | Response |
|---|---|
| The CLI control protocol is largely undocumented and can change in any update | One crate owns it; unknown messages are tolerated; tests replay recordings; the app warns on untested CLI versions |
| A shared MCP server mixes up state between sessions | Per-server setting: shared, per project or per session. See ARCHITECTURE §5 |
| Hibernation interrupts hidden work | A session hibernates only when the CLI reports no background tasks or scheduled wake-ups |
| Full-access sessions damage files | Action log, emergency stop, file rewind. Rewind does **not** undo shell commands, so git remains the real safety net |
| WebView2 exceeds its budget | Hidden panes are unmounted; memory is measured on each package |
| Anthropic's terms | Personal use through the unmodified CLI and the user's own sign-in. The terms do not mention wrappers like this one. Distribution to others has extra conditions and needs review first |

Subscription usage: as of the support page dated 2026-10-30, this kind of CLI use draws from the normal plan limits.

## 9. Open questions

1. **Live voice calls.** Neither dictation nor two-way calls of the extension are open to other programs. Karkhana uses Windows speech recognition, which needs "Online speech recognition" switched on for dictation, and Windows voices. This PC has only English ones; Urdu needs a language that Windows offers, and its quality is untested.
2. **Final name.** The public repository is called Panewright. The app still uses the placeholder Karkhana.
3. **Distribution.** The source is public under Apache 2.0. No built app is offered: that needs the review of Anthropic's terms in section 8 first.
