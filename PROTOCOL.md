# Claude CLI protocol, as Karkhana uses it

Most of this interface is not publicly documented, and it can change with any CLI update. Only `kk-proto` and `kk-claude` may contain knowledge from this file.

Studied on 2026-12-19 with CLI 2.1.353, the copy inside the VS Code extension. Each item is marked:

- **[run]** we ran it and saw the result
- **[seen]** found in the extension's code or a running process; not exercised by us
- **[assumed]** from general knowledge of the Agent SDK; confirm before relying on it

## 1. Starting a session

Arguments the extension passes [seen]. Our test runs used a similar set [run]:

```
claude.exe --output-format stream-json --input-format stream-json --verbose
  --permission-prompt-tool=stdio --include-partial-messages --replay-user-messages
  --setting-sources=user,project,local --permission-mode=<mode>
  [--resume=<session id>] [--mcp-config <json>]
```

- The working directory is the project folder.
- `--allow-dangerously-skip-permissions` is needed at start for a session that may later switch to Full. Pass it only for projects where the user enabled Full.
- Do not pass `--debug`. The extension does, but it only adds output for us to discard.
- With piped output the CLI runs non-interactively and, according to its help text, skips the workspace trust question. **Karkhana must ask that question itself** before the first session in a folder.

**Finding the CLI:** the path in settings, then `claude` on `PATH`, then the copy in the VS Code extension. Use the newest at or above the tested minimum, 2.1.353. The `claude.ps1` and `claude.cmd` files from npm are wrappers; find the real `claude.exe` behind them.

## 2. Framing

One JSON object per line, UTF-8, both ways [run]. Lines can be large: the `initialize` reply was 110 KB. Allow up to 64 MB per line. Closing stdin ends the process cleanly, in about 3 seconds [run].

## 3. Control requests from host to CLI

```json
{"type":"control_request","request_id":"r1","request":{"subtype":"initialize","hooks":{}}}
{"type":"control_response","response":{"subtype":"success","request_id":"r1","response":{}}}
```

Errors come back as `"subtype":"error"` with an `error` string. Replies can arrive out of order, and each request needs its own timeout.

### Verified [run]

| Subtype | Returns | Time after start |
|---|---|---|
| `initialize` | Slash commands, agents, models with effort levels, output styles, account, permission mode, `capabilities`, `session_state`, `work_in_flight` | 1.0 to 1.6 s |
| `mcp_status` | Every MCP server with status, transport, scope, tools | fast |
| `get_settings` | Effective settings and their sources | fast |
| `get_context_usage` | Tokens by category, limits, auto-compact threshold | 2.9 s |
| `get_usage` | Session cost, 5-hour and 7-day limits with reset times | 12.8 s |
| `reload_plugins` | Commands, agents, plugins, MCP servers, `error_count` | 13.1 s, later 0.6 s alone |
| `rewind_files` (`user_message_id`, `dry_run`) | `canRewind`, then `error` or `filesChanged`, `insertions`, `deletions` | fast |
| `cancel_async_message` | `cancelled`: false when it is too late | fast |
| `get_task_output` | `output`, `total_bytes`, `truncated` | fast |
| `stop_task`, `background_tasks` | Empty | fast |
| `reload_output_styles` | `available_output_styles`: names | fast |

The requests from `mcp_status` down were sent together, so the last two times include waiting for other work. Never hold up the interface for them.

MCP server states in `mcp_status` include `connected`, `pending`, `failed`, `needs-auth` and `disabled`.

File rewind needs `CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING=true` in the CLI's environment.

A sent message carries our own `uuid`. The CLI reports its fate as `command_lifecycle` with `command_uuid` and a state: `queued`, `started`, `completed`, `cancelled`, `discarded` or `refused`. `interrupt` with `send_now: true` and `message_uuid` stops the running turn; every queued message, not only that one, then starts the next turn. The answer has `send_now`: `stopped`, or `nothing_waiting` if it was too late. A plain `interrupt` also leaves the queue to be read at once [seen with 2.1.355]. `background_tasks` with `tool_use_id` lets a tool call that the turn waits for, such as a long Bash command, go on in the background; the answer has `backgrounded`, false if there was nothing to move. A user message with `priority: "later"` is read when the running turn ends; without a priority it is read at the next step of that turn. Karkhana sends without a priority, like the CLI and the VS Code extension. Earlier it used `later`, which made messages wait much longer than users of the CLI expect.

Background tasks marked `ambient: true` belong to the CLI itself. Do not count or show them.

`work_in_flight` holds `background_tasks`, `session_crons` and `busy`. The hibernation rule depends on it.

### Found in the extension [seen]

| Feature | Subtypes |
|---|---|
| Turn control | `interrupt`, `cancel_async_message`, `update_queued_message`, `end_session`, `side_question` |
| Model and mode | `set_model`, `set_permission_mode`, `set_max_thinking_tokens`, `apply_flag_settings` |
| Sessions | `rename_session`, `generate_session_title`, `export_conversation`, `rewind_files` (`user_message_id`, `dry_run`) |
| Background work | `background_tasks`, `stop_task`, `get_task_output` |
| MCP | `mcp_set_servers`, `mcp_toggle`, `mcp_reconnect`, `mcp_authenticate`, `mcp_clear_auth`, `mcp_message` |
| Settings views | `update_settings`, `list_permission_rules`, `get_hooks_listing`, `get_memory_dialog`, `get_skills_dialog`, `get_sandbox_dialog`, `reload_skills` |
| Account | `claude_authenticate`, `claude_oauth_callback`, `claude_oauth_wait_for_completion` |
| Remote | `remote_control` (`enabled`, `name`), `list_cloud_sessions`, `get_cloud_session` |
| Browser | `get_chrome_browsers`, `select_chrome_browser` |
| Dictation | `dictate` (section 7) |

### Done with a command instead of a request

| Task | Command |
|---|---|
| Plugins | `claude plugin list --json --available`, and `install`, `uninstall`, `enable`, `disable` |
| Permission rules | `claude edit-permission-rules --json`, with `{"op":"add","rules","behavior","destination"}` or `{"op":"remove","rule","behavior","source"}` on standard input |
| Sign in | `claude auth login` in a console window |

`edit-permission-rules` refuses to run when the app was itself started from a Claude Code session. This is a safeguard of the CLI. Show its message and do not work around it.

Start options used: `--effort`, `--chrome`, `--fork-session`, `--resume-session-at`.

The CLI does not apply `claudeInChromeDefaultEnabled` from `~/.claude.json` to sessions like ours (seen with 2.1.355), so the host reads it and passes `--chrome`. This adds no process and no measurable memory.

## 4. Messages from the CLI

| Type | Use |
|---|---|
| `system` / `init` | Session id, model, tools, mode. Sent with the first turn, not at start [run] |
| `stream_event` | Partial output while streaming [run] |
| `assistant`, `user` | Complete messages; tool calls and results are content blocks |
| `result` | End of turn: duration, usage, error |
| `system` / `session_state_changed` | `idle`, running or `requires_action`; drives our session states [seen] |
| `system` / `background_tasks_changed` | Background work changed [seen] |
| `system` / `commands_changed` | New slash command list [run] |
| `control_request` | The CLI asks the host something (sections 5 and 6) |
| `control_cancel_request` | Withdraw an earlier request; remove it from the approval queue [seen] |

Read the session id from the stream. Do not guess it from file names.

A user message [run]:

```json
{"type":"user","message":{"role":"user","content":[{"type":"text","text":"..."}]},"parent_tool_use_id":null}
```

Images are base64 `image` blocks in the same list.

## 5. Approvals

The CLI sends `can_use_tool` [seen] with `tool_name`, `input`, `permission_suggestions`, `blocked_path`, `decision_reason` and optionally `mcp_server`. The reply goes in the `response` field:

```json
{"behavior":"allow","updatedInput":{},"updatedPermissions":[]}
{"behavior":"deny","message":"The reason, which Claude reads"}
```

- "Always allow" returns the chosen entries of `permission_suggestions` as `updatedPermissions`. Never build permission rules ourselves.
- Claude's multiple-choice questions and plan approvals also arrive this way, as the tools `AskUserQuestion` [run] and `ExitPlanMode` [assumed]. They have their own views. A question is answered with `allow`, whose `updatedInput` is the original input plus `"answers": {"<question text>": "<chosen label>"}`; several choices are joined with a comma [run for one choice].
- Allow rules in the user's own Claude settings, such as `Bash(*)`, still apply in `manual` mode, so the CLI does not ask for those [run]. `AskUserQuestion` asked even so.
- A request we cannot interpret is shown to the user as raw input. It is never approved automatically.

## 6. Host-served MCP servers

This makes the shared pool possible. All of it is [run] unless marked.

**1. Claim the servers at start.** The name must match exactly. Servers from plugins are named `plugin:<plugin>:<server>`.

```
--mcp-config {"mcpServers":{
  "blender":{"type":"sdk","name":"blender"},
  "plugin:aws-core:aws-mcp":{"type":"sdk","name":"plugin:aws-core:aws-mcp"}}}
```

**2. Repeat the names** in `initialize`: `"sdkMcpServers":["blender","plugin:aws-core:aws-mcp"]`.

**3. Answer** the CLI's messages:

```json
{"type":"control_request","request_id":"x","request":{"subtype":"mcp_message","server_name":"blender","message":{"jsonrpc":"2.0","id":0,"method":"initialize","params":{}}}}
{"type":"control_response","response":{"subtype":"success","request_id":"x","response":{"mcp_response":{"jsonrpc":"2.0","id":0,"result":{}}}}}
```

Observed order: `initialize`, `notifications/initialized`, `tools/list`. Notifications also need a control response. For messages from server to session, the host sends `mcp_message` to the CLI [seen].

Findings:

| Test | Result |
|---|---|
| Claim all six local servers by exact name | None started by the CLI. 167 MB total. Connectors present |
| Claim only the user-wide servers | Plugin servers still started. A plugin server previously hidden as a duplicate also appeared |
| Add `--strict-mcp-config` | Also 165 MB, but **removes claude.ai connectors and plugins. Do not use** |
| `deniedMcpServers` through `--settings` | Works, but the tools disappear instead of being shared |

So claim **every** local server, including plugin ones. To learn them, ask `mcp_status` right after `initialize` [run]. It gives exact names, commands and arguments, but **not environment variables**. Read those from the configuration files, and leave a server to the CLI if its entry is not found. Repeat with the new claims until no `stdio` server is listed, because a claim can reveal a plugin's duplicate.

Claimed servers are missing from `mcp_status` for a moment after start. An incomplete list does not mean failure [run].

Not yet tested: a tool call made by Claude through the pool to a real server, images in results, elicitation, and permission rules for claimed plugin servers.

## 7. Dictation

`dictate` takes an `op`: `start` (with `language`, `max_seconds`), `audio` (with `pcm`, base64 of 16-bit samples), `stop` or `cancel` [seen]. Transcripts come back in the replies. A session started by us answers that dictation is not supported, and we do not pretend to be the VS Code extension to get it [run]. We did not find two-way voice calls in this interface.

So Karkhana uses Windows, inside its own message box. The window process opens a continuous recognition session (`Windows.Media.SpeechRecognition`, English) and reports guesses and finished parts to the page, which writes them at the caret. It closes by itself after 30 seconds without words or after 5 minutes, and when the window is hidden. Windows does this only while "Online speech recognition" is switched on (error `0x80045509` otherwise), and then Microsoft's service turns the sound into text. The message box says so, opens that settings page on request, and offers the Windows voice typing panel (Win+H) instead.

Voice mode sends after a pause of 2 seconds and reads the answer with an installed Windows voice.

## 8. Files on disk

Transcripts are in `~/.claude/projects/<encoded folder>/<session id>.jsonl`. Records include `user`, `assistant`, `attachment`, `system`, `ai-title`, `last-prompt`, `file-history-snapshot` and others [run]. Read only. Never edit them, and never open `.credentials.json`.

## 9. When the CLI updates

1. Run the live contract test against the new version.
2. Compare the subtype list and the shape of the `initialize` reply with the recorded fixtures.
3. Update the types, this file and the tested version range together.

On an untested newer version, the app shows a notice and keeps working. If MCP claiming fails there, it falls back to letting the CLI start its own servers and says that memory use will be higher.
