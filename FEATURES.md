# Karkhana: features

Everything here is part of the first release. **Done when** is the acceptance check. Feature ids are used in commits and tests.

## 1. Daily use

1. Open the app. Every project, pane and session is where it was left. Nothing heavy is running yet.
2. Type in a pane. Its session wakes and starts working. Do the same in the others.
3. Watch the dashboard, not the panes. It shows who is working, who has finished and who needs an answer.
4. Answer approvals from any project in one list.
5. Read the short summary when a session finishes, check the diff, commit.

## 2. Window layout

```
┌────┬───────────────────────────────────────────────┬────────────┐
│    │ ● api   ◐ website   ! etl   ○ game       [+]  │ Needs you 2│
│ P  ├───────────────────────┬───────────────────────┤            │
│ r  │ api        Auto  main │ website    Full  dev  │ etl        │
│ o  │ Chat│Code│Term│Git    │ Chat│Code│Term│Git    │ Run: npm … │
│ j  │                       │                       │ [Allow][No]│
│ e  │ conversation          │ conversation          │            │
│ c  │                       │                       │ api        │
│ t  │ [ message…         ➤] │ [ message…         ➤] │ Question…  │
│ s  ├───────────────────────┼───────────────────────┤            │
│    │ etl                   │ game                  │            │
├────┴───────────────────────┴───────────────────────┴────────────┤
│ 3 live · 7 asleep · 1.1 GB · 5h limit 42% · week 18%    [STOP]  │
└─────────────────────────────────────────────────────────────────┘
```

The built window differs from this first sketch: it follows VS Code. Sessions are listed under their project in the side bar, with state, current step and time, instead of in a top strip. Each pane has a tab. "Needs you" opens only while something waits.

Session marks: turning ring working, ✓ finished and unread, triangle needs you, dot ready, circle asleep, ✕ failed. Each has its own shape as well as colour.

**Visual style:** clean like VS Code, with its Dark Modern and Light Modern colours, and two warm themes (dark and light). Icons are VS Code's own set, [Codicons](https://github.com/microsoft/vscode-codicons) (CC BY 4.0), as a 150 KB font. Files, folders and tool calls have an icon and a muted colour by type; the frame around them stays neutral, with one warm accent for what is chosen. Colour is otherwise kept for status. Tool calls are single rows that open on click, joined by a line; a command shows itself and its output opens on request. Above a conversation stand its name (click to rename), the history of the folder with a search, and a button for a new one; an empty conversation offers the last ones. A new or earlier conversation opens in the chat that the project already has; the one that was there stays open. A finished background task shows as a line, not as a message of the user. Karkhana does not use Anthropic's logo or name in its own branding. A menu bar (File, Edit, View, Go, Session, Run, Terminal) with a search for commands and buttons for the most used ones; every command shows its keys, and is grey where it cannot work. Full keyboard use and visible focus.

## 3. Projects and panes

| Id | Feature | Done when |
|---|---|---|
| P1 | Add folders as projects by dialog, drag and drop, or `karkhana <folder>` | A second start of the app adds the folder to the open window |
| P2 | Split panes right or down, drag to resize and rearrange, maximise one | 8 panes work at 1920×1080; a layout survives a restart |
| P3 | One row of tabs per project: Files, Claude, then open files, and Terminal. A new file takes the place of the last one, unless its tab is kept (double-click) or has unsaved changes. Tabs are dragged to change their order, and to the edge of the pane to stand beside each other. Files, Claude and Terminal can be hidden, which leaves a small button in their place; files close fully. Git is in the sidebar, with comparisons as file tabs | Switching takes under 100 ms; nothing typed is lost when tabs move or hide; the arrangement survives a restart and a change of project |
| P4 | Saved workspaces, such as "Work" and "Personal" | Switching workspace does not stop running sessions |
| P5 | Several sessions per project, optionally each in its own git worktree | Two sessions in one project do not edit the same files when worktrees are used |
| P6 | Ask for trust on first opening a folder | No session, project MCP server or language server starts before that |

## 4. Claude chat

Same abilities as the VS Code extension.

| Id | Feature | Done when |
|---|---|---|
| C1 | Live conversation: text, thinking, tool calls, command output, diffs, subagents, to-do lists. Pointing at a row shows its time, and how long a tool call took | Every message type in the recorded fixtures has a proper view; unknown ones show as a raw row |
| C2 | Message box: multiple lines, `/` for commands and skills, `@` for files, history, draft saved | A draft survives a UI crash |
| C3 | Attach files, pasted images, screenshots, selected code or terminal text | An image pasted with Ctrl+V reaches Claude |
| C4 | Queue messages while Claude works, as in the CLI: Claude reads them all when its current step ends. Edit or remove each one, or send now, which stops the step. Up in the empty box takes the whole queue back for editing; Enter in the empty box sends it now. Esc interrupts, and Claude then reads the queue | Stopping shows within 1 second |
| C5 | Choose model, effort, thinking and fast mode | Choices come from the CLI, never a fixed list |
| C6 | Session list: search, rename, group, archive, resume, fork, export | The list opens under 300 ms with 439 saved sessions |
| C7 | Rewind code, conversation or both to an earlier message | Shows affected files first and states that shell commands are not undone |
| C8 | Context meter with breakdown; compact | Matches the CLI's figures |
| C9 | Views for MCP servers, plugins, skills, hooks, memory, permissions, output styles | A change made here is visible in the plain CLI too |
| C10 | Account and usage: sign in or out, 5-hour and weekly limits, reset times | Sign-in happens in the CLI's own flow |
| C11 | Remote Control on or off for each session | A session can be continued from the phone |
| C12 | Focus view: only messages, everything else folded | One shortcut |
| C13 | "Open in terminal": continue the session in the normal CLI | The same session is never live in both places |
| C14 | Correct Urdu and mixed text in messages and the message box | Urdu sentences containing English words and file paths read in the right order |

## 5. Control centre

Made for the user's main complaint: switching between sessions all day.

| Id | Feature | Done when |
|---|---|---|
| A1 | Dashboard: every session's state, current step, elapsed time and memory | Correct within 1 second |
| A2 | One approval list for all projects, usable by keyboard: allow, always allow, deny with reason | Answering never requires opening the pane |
| A3 | Questions and plans from Claude are answered in the same list | Plans can be commented on and sent back |
| A4 | Windows notifications when a session needs the user, finishes or fails; per project settings | Clicking opens that pane; several at once are grouped |
| A5 | Two-line summary when a turn ends: what changed, what is open | Built from the turn's own last message and file list, at no extra usage |
| A6 | "Next" shortcut jumps to the session that has waited longest | Ten sessions can be cleared without the mouse |
| A7 | Access profile per project: Ask, Edits, Plan, Auto, Full | See ARCHITECTURE §11 |
| A8 | Set tools once: MCP servers, skills, plugins, connectors, browser and desktop access apply everywhere | A newly added project needs no setup |
| A9 | Send one message to several selected projects | Shows the target list before sending |
| A10 | Emergency stop for all sessions, by button and global shortcut | Everything stopped within 4 seconds |
| A11 | Action log, filter by project, tool and time | Includes actions taken in Full |
| A12 | Automatic hibernation, with pin to keep a session awake | See ARCHITECTURE §4; no background work is ever lost |
| A13 | Reusable prompts and scheduled prompts per project | A missed schedule is reported and does not run late without asking |
| A14 | Central Claude: tell one session which projects to build, where and what; it makes or clones the folders and starts a separate Claude session in each, which appears in its own pane. It can ask how they are doing, send a follow-up or stop one | The user approves one plan card listing every folder, address and task. Each started session keeps asking for its own approvals; a plan is never approved for good |

## 6. Code, terminal, git

| Id | Feature | Done when |
|---|---|---|
| E1 | File tree with create, rename, move and delete to Recycle Bin | Smooth in a folder with 50,000 files |
| E2 | Editor: highlighting, multiple cursors, folding, find and replace, split, minimap off by default | Opens a 1 MB file under 300 ms |
| E3 | Review Claude's edits as a diff; accept or reject each part | Rejected parts are reverted exactly |
| E4 | Open by name, and search text in one or all projects | First results under 500 ms |
| E5 | Language servers: completion, errors, hover, definition, references, rename, format | Works for Rust, TypeScript and Python; offers to install a missing server |
| E6 | Debugger: breakpoints, stepping, variables, call stack | Works for Rust, Node and Python |
| E7 | "Fix with Claude" on an error or failed command | Sends file, position and message |
| T1 | Terminals per project: several, split, PowerShell, cmd or Git Bash | `vim` and `htop`-style programs draw correctly |
| T2 | Links and file paths clickable; output can be sent to Claude | |
| T3 | Detect dev servers and show their address | |
| G1 | Git status, staging by part, commit, push, pull, branches, stash, history. The view is split like VS Code's: changes above, the history with its graph below. Each half scrolls on its own | Uses the user's own git settings and hooks. The line between the halves can be dragged, its place is kept, and a double-click puts it back in the middle |
| G2 | Conflict view, with an option to ask Claude | |
| G3 | Commit message suggested by Claude on request | Never commits by itself |
| G4 | Pull requests through `gh` when installed | |

## 7. Appearance and commands

| Id | Feature | Done when |
|---|---|---|
| X3 | Import VS Code colour themes and snippets | |
| X4 | Command palette covering every action | |
| X5 | Custom keyboard shortcuts, with a VS Code preset | Conflicts are shown |
| X6 | Interface in English. Other languages only if the user asks later | All texts are in one file |

Karkhana has no extension system of its own (decided 2026-12-20), and VS Code extensions do not run in it. [PROJECT.md §3](PROJECT.md#3-non-goals) explains why. Claude Code plugins, skills and connectors all work, because the CLI runs them.

## 8. Voice and computer access

| Id | Feature | Done when |
|---|---|---|
| V1 | Dictate into the message box: the microphone button or Ctrl+D starts and stops it, and holding either down records only while held. With `parakeet.dll` (whisper.cpp) and its model in the tools folder, the words are written on this PC and appear while being said, without "um", "uh" and stutters. A process of its own (`karkhana.exe speech`) holds the model, about 500 MB, only while the microphone is open. Without them, Windows speech recognition writes the words | Text appears at the caret while speaking; Esc or typing ends it; nothing is sent until the user confirms. With Windows recognition and without the setting it needs, the box says so and offers to open it |
| V2 | Voice mode, off until chosen: a pause of 2 seconds sends the message and the answer is read aloud; spoken approval requests | Uses installed Windows voices; the microphone is closed while the answer is read |
| V3 | Voice commands for the control centre, such as "what is waiting?" | Approvals for risky actions still need a key or click |
| B1 | Browser use through Claude in Chrome. Follows Claude Code's own "on by default" setting; each session can be switched on or off by itself | Works from any pane; set up once |
| B2 | Desktop control: see the screen, use mouse and keyboard | One session at a time; moving the mouse pauses it |

Urdu in V1 to V3 depends on the speech languages installed in Windows. See [PROJECT.md §9](PROJECT.md#9-open-questions).

## 9. Default shortcuts

| Keys | Action |
|---|---|
| Ctrl+Shift+P | Command palette |
| Ctrl+P | Open file by name; `:12` at the end goes to a line |
| Ctrl+B | Show or hide the sidebar |
| Ctrl+Shift+E | Files |
| Ctrl+1 to 9 | Go to pane |
| Ctrl+\ | Split pane |
| Ctrl+Shift+M | Maximise or restore pane |
| Ctrl+Shift+Space | Next session that needs you |
| Ctrl+Alt+Space | Voice command |
| Ctrl+D | Dictate, while in the message box |
| Ctrl+Shift+A | Approval list |
| Ctrl+` | Terminal |
| Ctrl+Shift+F | Search all projects |
| Ctrl+Shift+G | Git |
| Ctrl+Shift+D | Run and debug |
| F12, Shift+F12, Ctrl+F12 | Definition, references, implementations |
| F2, Ctrl+., Shift+Alt+F | Rename symbol, quick fix, format file |
| Alt+Left, Alt+Right | Back and forward between places |
| F5, Shift+F5, Ctrl+Shift+F5 | Start or continue, stop, restart a program |
| F9, F6 | Breakpoint on this line, pause |
| F10, F11, Shift+F11 | Step over, into, out |
| Ctrl+S, Ctrl+W, Ctrl+Tab | Save, close, next file |
| Ctrl+F, Ctrl+H, Ctrl+G | Find, replace, go to line |
| Alt+Click, Ctrl+D | Add a cursor, select the next same word |
| Alt+K | Add the selected lines to the message |
| Alt+Z | Wrap long lines |
| Alt+F5, Shift+Alt+F5 | Next and previous change by Claude |
| Ctrl+Alt+F | Focus view |
| Esc | Interrupt this session |
| Ctrl+Alt+Shift+Esc | Emergency stop, works system-wide |
