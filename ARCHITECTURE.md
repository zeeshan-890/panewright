# Karkhana: architecture

This file says how the app is built. Reasons for the main choices are in [PROJECT.md §4](PROJECT.md#4-decisions).

## 1. Principles

1. **Use nothing until it is needed.** Sessions, MCP servers, language servers and panes start on demand and stop when idle.
2. **Every buffer has a limit.** No unbounded channel, list or cache anywhere.
3. **Separate by blast radius.** Anything that can crash, leak or hang runs in a process we can kill without losing anything else.
4. **The host owns state; the UI only shows it.** The window can be closed, crash or reload at any time.
5. **Never block the two critical threads:** the UI thread and the async runtime workers.

## 2. Processes

```
karkhana.exe                  UI process: window, WebView2, tray, microphone
  └─ msedgewebview2.exe ×n    one browser instance for all panes
        │
        │ named pipe, current user only
        ▼
karkhana.exe host             Host process: owns all state and all child processes
  ├─ claude.exe ×n            one per LIVE session; none for hibernated ones
  ├─ MCP servers ×1 each      shared by all sessions, started on first use
  ├─ shells (ConPTY)          one per open terminal
  ├─ git.exe                  short-lived
  └─ language servers,        on demand, stopped when idle
     debug adapters
```

Both roles are the same executable started with a different argument, so there is one file to ship and update.

| Process | If it dies | What the user notices |
|---|---|---|
| WebView2 renderer | UI process reloads the page and asks the host for current state | A brief flash; composer drafts are kept by the host |
| UI process | Host continues. Reopening the app reattaches | Sessions keep working meanwhile |
| Host | Windows closes all its children. The UI restarts it once, then backs off | Live sessions come back by resuming from their transcripts; the turn in progress is interrupted and marked |
| One `claude.exe` | Only that session becomes Crashed | A Resume button in that pane |
| An MCP server | The pool restarts it; calls in progress return an error to Claude | Usually nothing |

The host is the one process whose loss is expensive. So it does no rendering and keeps parsing of untrusted data inside supervised tasks.

### The speech process

`karkhana.exe speech` is started by the window process when the microphone opens, only if `parakeet.dll` and its model are in the tools folder, and ends when the microphone closes or after 60 s without a request. It loads the model once (about 500 MB) and writes down the phrase so far, sent again about every 0.6 s of new sound, over its standard input and output. It is in a job object like any child, each request has a 90 s limit, and a crash in the library costs only that dictation. The FFI is in `kk-platform` and follows `parakeet.h` of whisper.cpp release b5907.

### Process ownership with job objects

- Every child is started suspended, placed in a Windows job object, then resumed. No child can escape by being quick.
- The host's top-level job uses `KILL_ON_JOB_CLOSE`, so no orphans remain, even after a host crash.
- Each session has its own nested job. That gives an accurate memory and CPU figure per session, and an emergency stop that ends the whole process tree.
- Jobs allow explicit breakaway, because Claude's background service and programs launched from a terminal may legitimately outlive the session.
- Each terminal has its own job outside the host's job. Closing a terminal ends the console programs in it; programs with a window of their own, such as an editor started from it, stay. "Open in terminal" and sign-in use these terminals, not an outside console.
- Files and folders opened in other programs are not our children. They start outside the job and stay when Karkhana closes.

### Quitting

Closing the window leaves the host running with a tray icon while any session is working. Quit from the tray lists running sessions and asks first. With nothing running, the host exits with the window.

## 3. Threads

The machine has 8 logical CPUs, and the Claude and MCP processes need them more than we do.

**UI process**

| Thread | Job | Rule |
|---|---|---|
| Main | Win32 and WebView2 message loop | No file, pipe or lock waits |
| Tokio, 2 workers | Pipe to the host, forwarding to the page | |
| Audio, 1, only while recording | Microphone capture into a lock-free ring | No allocation in the callback |

**Host process**

| Thread | Job | Rule |
|---|---|---|
| Tokio, 4 workers | All session, MCP, language server and pipe I/O | No task may run over 10 ms without yielding |
| Tokio blocking pool, at most 512 | Waiting for the output of child processes (2 threads per session, 1 per MCP server), file reads, directory listing, search | File work is bounded by a semaphore per kind. The limit was 8 at first; six MCP servers and one session filled it, and the next session was never heard |
| State writer, 1 task on the blocking pool | Writes `state.json`, at most every 500 ms | A hard crash loses at most the last half second |
| Terminal reader, 1 per terminal | ConPTY reads are blocking | 256 KB stack |
| Watchdog, 1 | Detects a stalled runtime and records which tasks were running | Independent of Tokio |

Search and indexing run at below-normal priority so typing and streaming stay smooth.

### One actor per session

Each session is one Tokio task that owns all of that session's state. Others send it messages; nothing else locks or touches its data. Actors publish what the window should show to one board behind a short, synchronous lock; each window reads from it whatever changed since its last update, so a slow window gets fewer, larger updates and no queue grows. This removes most deadlocks and data races by design.

```
stdin writer ◄── bounded(64) ── SessionActor ◄── bounded(256) ── stdout reader
                                     │  ▲
                        state store ◄┘  └── commands from UI, approvals, governor
stderr drain ──► 64 KB ring, kept for crash reports
```

A supervisor watches every actor. A panic is caught at the task boundary, logged, and turns that one session into Crashed.

## 4. Session life cycle

| State | `claude.exe` running | Meaning |
|---|---|---|
| Cold | no | Known from disk, never opened in this run |
| Starting | yes | Process started, waiting for the `initialize` reply |
| Idle | yes | Ready for a message |
| Running | yes | Claude is working |
| NeedsYou | yes | Waiting for an approval or an answer |
| Background | yes | Turn finished, background task or scheduled wake-up pending |
| Hibernated | no | Stopped by us to save memory; can resume |
| Crashed | no | Ended unexpectedly; can resume |

**Hibernate** when all of these hold: Idle for 10 minutes, no background tasks, no scheduled wake-ups, no queued message, no pending approval, Remote Control off, not pinned by the user. Close stdin, wait up to 5 seconds, then end the job. The CLI took about 3 seconds to exit in our tests.

**Wake** when the user focuses the composer or sends a message: start with `--resume <session id>`. A new session answered `initialize` in 1.0 to 1.6 seconds in our tests. Resuming a very large transcript was not measured.

Opening a hibernated session only to read it does not wake it. Its history is read straight from disk.

**A crash** resumes automatically once if the session was Idle. If it was Running, the user decides, because repeating a half-finished command can do harm.

### Memory governor

Every 5 seconds the host checks free physical memory and each job's usage.

| Free memory | Action |
|---|---|
| Above 2.5 GB | Normal |
| 1.5 to 2.5 GB | Hibernate idle sessions after 1 minute; stop idle language servers |
| Below 1.5 GB | Hibernate all eligible sessions now; ask before starting another |

The governor never stops a session that is Running, NeedsYou or Background.

## 5. Shared MCP servers

The largest memory saving in the design. Test results are in PROJECT.md §1; message details are in [PROTOCOL.md §6](PROTOCOL.md#6-host-served-mcp-servers).

**How it works.** When starting `claude.exe`, the host declares each local MCP server as one that it serves itself, under the exact name the CLI would use. The CLI then does not start its own copy. It sends MCP messages to the host over the existing stdin and stdout, and the host forwards them to one shared process. No network port is opened.

Because names are unchanged, tool names, permission rules and skills that mention them keep working. Remote servers and claude.ai connectors are not touched; the CLI keeps handling them.

**Routing.** Each session gets a virtual connection.

- Request ids are rewritten on the way in and restored on the way out.
- Progress and cancellation messages go only to the session that made the call.
- List-changed notifications go to every attached session.
- Requests from a server back to a client (roots, sampling, elicitation) go to the session whose call is in progress. If that is ambiguous, they are refused, never guessed.
- One session can have 4 calls in progress per server, so it cannot starve the others.

**Lazy start.** The host caches each server's tool list on disk, keyed by command, arguments and version. It answers the first listing from the cache and starts the real process on the first tool call. If the real list differs, it updates the cache and sends list-changed. A shared server stops 5 minutes after its last use.

**Sharing level,** set per server:

| Level | Use for | Default for |
|---|---|---|
| Shared | Servers with no per-client state | User-wide servers |
| Per project | Servers that depend on the working folder | Servers from a project's `.mcp.json` |
| Per session | Servers that keep state per client, such as browser automation | Nothing; chosen by the user or a built-in list |
| Native | Anything that misbehaves in the pool | Nothing; the CLI starts it itself |

The user chooses the level on the MCP page; it is saved by server name, and running sessions start again when they are idle. A level other than Native makes the process belong to a project folder or a session (`ServerSpec.owner`).

Project `.mcp.json` servers start only after the user trusts that project. Environment variables for servers can contain secrets: they are read at start, held in memory only, and never logged or stored.

## 6. Data flow and back-pressure

### Claude output

Streaming produces many tiny pieces. Queuing them for a slow UI would grow without limit, so the host **syncs state** and does not queue events.

1. The stdout reader always drains, so `claude.exe` is never blocked by us.
2. Each piece is appended to the block it belongs to, and the block's revision increases.
3. Every 33 ms, the host sends each visible pane what changed since the revision that pane last confirmed.
4. A pane that falls behind gets one larger update later. Nothing piles up.

Hidden panes receive only status changes.

### Terminal output

Terminal bytes cannot be merged, so they use flow control. The host stops reading a terminal when 512 KB is unconfirmed by the UI, which makes the program in it wait, as any terminal does. A hidden terminal keeps the last 1 MB and drops older output. When it is shown again, that data is replayed, and a resize signal makes full-screen programs redraw.

### History

- The CLI's `.jsonl` files are the source of truth, and we never write to them.
- The host stores an index only: byte offsets every 100 records, title, times, status.
- Reading is by seek and stream. A 1.1 GB file is never loaded whole. Any record over 1 MB is loaded only when opened.
- A pane holds up to 200 messages. Scrolling up fetches the previous page and drops the far end.
- The file format is internal to Claude Code. Unknown record types are skipped and counted, never fatal.

### Host pipe

`\\.\pipe\karkhana-<user>`, restricted to the current Windows user, refusing remote clients, with a random token checked at connection. Frames are `[u32 length][u8 kind][payload]`, 48 MB at most, so that a 15 MB picture or a 5 MB text fits with its JSON overhead. Requests for files, searches and shells run beside the others (64 at a time), so a slow disk does not delay an approval. Control messages are JSON, so logs are readable; terminal data is raw bytes. A version number in the handshake rejects a mismatched UI.

## 7. Storage

| Location | Content | Limit |
|---|---|---|
| `%APPDATA%\Karkhana\settings.json` | User settings, hand-editable | |
| `%LOCALAPPDATA%\Karkhana\state.json` | Projects, layout, open sessions, drafts | Small; rewritten as a whole |
| `%LOCALAPPDATA%\Karkhana\logs\actions.jsonl` | Action log, one line per action, secrets masked | 2 files of 20 MB |
| `%LOCALAPPDATA%\Karkhana\backups\` | Text typed in the editor and not saved yet | 500 files of 5 MB |
| `%LOCALAPPDATA%\Karkhana\reviews\` | Files as they were before Claude changed them, until reviewed | 500 files of 5 MB |
| `%LOCALAPPDATA%\Karkhana\cache\` | MCP tool lists, thumbnails | 50 MB |
| `%LOCALAPPDATA%\Karkhana\logs\` | Rotating logs and crash dumps | 50 MB |

These files replace the SQLite database that was planned first: the state is a few kilobytes and is always read whole, and the log is only appended. This saves a large dependency and its memory. State and settings are written to a temporary file and then swapped in.

## 8. Crates

```
crates/
  kk-app        main(): chooses ui or host; Tauri shell, tray, audio
  kk-host       Supervisor, session registry, governor, pipe server
  kk-ipc        Message types between UI and host; generates TypeScript types
  kk-proto      CLI protocol types and parser; no I/O
  kk-claude     Finding and starting the CLI, session actor, approvals, history
  kk-mcp        Shared MCP pool and the built-in desktop server
  kk-term       ConPTY terminals
  kk-files      Tree, watching, reading, saving, search, backups, reviews
  kk-git        git.exe wrapper
  kk-lsp        Language server client and registry
  kk-dap        Debug adapter client
  kk-store      State file, action log, settings
  kk-platform   All unsafe Win32 code: jobs, pipes, process start, memory, input
ui/             TypeScript, SolidJS, Vite, CodeMirror 6, xterm.js, Codicons (icon font, 150 KB)
```

Dependency rules: `kk-proto`, `kk-ipc` and `kk-platform` depend on no other `kk-` crate. Feature crates do not depend on each other; `kk-host` connects them. The exception is `kk-dap`, which uses `kk-lsp` for the message format that both protocols share and `kk-files` for paths. `kk-claude` may use `kk-ipc`, because it turns CLI replies into the pages the window shows. `unsafe` is allowed only in `kk-platform`.

Main libraries: `tokio`, `tauri` 2, `serde`, `windows`, `notify`, `ignore` and `grep-searcher` (the ripgrep engine), `tracing`, `thiserror`. Exact versions are pinned when the workspace is created.

## 9. Interface layer

- **One page for all panes.** No frame or webview per pane.
- **Hidden panes are unmounted.** The host holds their state, so nothing is lost.
- **Long lists are virtualised:** chat, file tree, diffs, search results.
- **Only the last block re-renders while streaming.** Finished blocks are parsed once.
- **Heavy parts load on first use:** editor, terminal, diagrams, maths.
- **A pane is the row of tabs of one project.** Its parts (files, conversation, editor, terminal) lie side by side in one grid, so moving one never builds another again.
- **Terminals** use WebGL for visible panes only, with a fallback for weak graphics. PowerShell and Git Bash mark their prompts and exit codes with OSC 133, which the window reads to offer help with a failed command.
- **Text direction is set per paragraph** (`dir="auto"`), and code is always left to right, so Urdu and English mix correctly.
- **When minimised,** the page is suspended and WebView2 is told to use its low memory level.

Model output is untrusted. Markdown is sanitised, the content security policy blocks remote scripts and images, and links open in the browser only for `http` and `https` and show their real address on hover. The page has no direct file or shell access. Every action goes through a typed host command.

## 10. Workspace tools

**Files.** The tree loads one folder at a time. One watcher per open project skips ignored folders; if Windows reports lost events, the visible folders are rescanned. Saving writes into the file itself, so that its permissions, links and watchers stay, and puts the old content back if writing fails. Encoding and line endings are kept. If the file changed on disk meanwhile, nothing is overwritten; the user can compare, take the version on disk, or keep theirs. Of files over 5 MB, the first 5 MB open read-only.

**Editor.** Panes that show the same file share one buffer (`ui/src/buffers.ts`); each keeps its own cursor and undo history. Unsaved text is sent to the host one second after the last key and when the window loses the focus, so it survives a crash.

**Reviewing.** The host remembers what a file was before Claude's first change to it, from the CLI's own edit results. Changes made by shell commands are not in those results, so they are not listed. Accepting a part moves it into the remembered text. Rejecting a part restores it in the file.

**Git.** Status uses `git status --porcelain=v2` with optional locks off, so it does not collide with Claude's own git commands. Refreshes are merged to at most one per second per project.

**Language servers.** One per project and language, started when a matching file is opened, stopped after 10 idle minutes, at most 3 alive at once. They can use a lot of memory, so they count toward the governor. They start only in trusted projects. The user can switch them off for one project.

**Debugger.** Each debugged program has one task (`kk-dap`) that owns its debug adapter: debugpy, js-debug or CodeLLDB. Adapters may open further connections for parts of a program, so ids of threads, frames and values name their connection. Only trusted projects can start programs, at most 8 at once. Configurations come from `.vscode/launch.json` and from the open file, `package.json` and `cargo metadata`. Breakpoints are saved in the state file and move with the text. A missing debugger is installed only when the user asks; js-debug and CodeLLDB are downloaded in a fixed version and checked by SHA-256. Not supported: `preLaunchTask`, `postDebugTask`, `envFile`, and typing into the program.


## 11. Access and safety

The user wants sessions with full access and no needless questions. The design gives that, and keeps a way to stop and review.

| Profile | CLI mode | Behaviour |
|---|---|---|
| Ask | `manual` | Asks before each sensitive action |
| Edits | `acceptEdits` | File edits run; commands ask |
| Plan | `plan` | Reads and plans only |
| Auto | `auto` | Claude Code decides what needs asking |
| Full | `bypassPermissions` | Never asks |

A profile is saved per project. Full must be turned on once per project, and its pane carries a permanent red marker. MCP servers, skills, plugins, connectors and browser access are set once and apply to all projects unless a project overrides them.

**Approvals.** The host keeps one queue for all sessions. A request stays until it is answered, cancelled by the CLI, or its session ends. If the UI is closed, requests wait and a Windows notification is shown. Nothing is ever approved by a timeout or a failure.

**Emergency stop.** A global shortcut and a toolbar button: send `interrupt` to every session, then end the process tree of any that has not stopped within 3 seconds.

**Action log.** Every tool call with time, session, tool, short input, decision and result. Known secret patterns are masked.

**Desktop control.** A built-in MCP server named `desktop` (`kk-mcp/src/desktop.rs`, Win32 in `kk-platform/src/desktop.rs`) offering screenshots, mouse and keyboard. It is claimed only for sessions that switched it on ("Use this PC"); a server of the user with the same name goes first. Its tool calls go through the CLI's normal permission rules.

- **One holder.** A session takes control with its first action and gives it back when its turn ends, on interrupt, stop, sleep or close, or after 5 idle minutes.
- **Shown.** A bar at the top of the main screen and a mark in the status bar. Screenshots do not contain the bar.
- **The user goes first.** Low-level hooks on their own thread ignore injected input, so only physical input counts: any key or button, or a mouse movement of more than a few pixels. It pauses the holder until the user presses Continue, or allows one of its actions. A paused call waits 10 minutes, then fails. If the hooks cannot be installed, nothing is done at all.
- **Pictures** are PNG, at most 1456 pixels on the long side. Positions in actions refer to the last picture of a whole screen. Every action returns a new one.
- **Limits.** Programs that run as administrator do not accept the input.

## 11a. The central session

One session of the app is marked `conductor` (menu: Central Claude). It lives in a folder of its
own in the data folder and has one extra built-in MCP server, `conductor`, answered inside the
host like `desktop`, with no process of its own. Its tools:

- `start_projects` takes up to 12 projects (`folder` as a full path, `clone_url`, `task`,
  `profile`). For each it makes the folder or clones the address (`kk-git::clone_into`, which
  takes only web, ssh and git addresses), adds and trusts the project, opens a new ordinary
  session in it (`led_by` names the central session) and sends the task. Each project runs in its
  own `claude.exe`, so a crash or a long task in one touches no other.
- `status` shows the sessions it started: state, current step, end of the last answer. It only
  looks, so it is answered without a question.
- `send` and `stop` work only on sessions that this central session started.

Safety: `start_projects` is a normal tool request. The user sees one plan card with every
folder, address and task, and answers once. It is never offered as "always allow". Folders must
be full paths, without `..`, not a drive and not a system place. The profile can only be ask,
edits or plan; a project that was trusted before keeps its own. The started sessions ask the user
for their own approvals, and the central session cannot answer them. At most 40 sessions can be
started by one central session. New sessions reach the window as `State.arrivals` (the newest
20, with a growing number), and the window puts each in a pane beside the others.

## 12. Reliability rules

- `unwrap`, `expect`, `panic!` and unchecked indexing are lint errors outside tests.
- Every external wait has a timeout. Every restart uses increasing delays and a limit.
- Unknown protocol messages are kept as raw JSON and shown as a plain row.
- Every started process is tied to a job, every task to a supervisor, every channel to a capacity.
- Crash dumps and logs stay on the PC. There is no telemetry.

## 13. Testing

| Kind | What it proves |
|---|---|
| Protocol replay | Recorded, scrubbed CLI output parses correctly, including truncated and unknown messages |
| Fake CLI | A test program that plays scripts: slow, crashing, flooding, never answering |
| Live contract test | Real CLI, control requests only, no prompt sent: start-up, MCP claiming, connectors still present |
| Pool test | 10 virtual sessions with interleaved calls: no reply reaches the wrong session |
| Fault injection | Kill each process type in each state; check recovery and no orphans |
| Budget run | Measures every budget in PROJECT.md §5 and fails on a breach |
| Soak | 24 hours, 10 projects, scripted activity: memory must level off |
