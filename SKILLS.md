# Karkhana: procedures

Repeatable procedures for this project. When coding starts, each becomes `.claude/skills/<name>/SKILL.md` so Claude Code can load it on demand. Until then, read the relevant section here.

## preflight

**Use when** setting up the PC or when a build fails for environment reasons.

1. Check free space on C:. Below 20 GB, stop and tell the user what is large. Do not delete anything without approval.
2. Check for a Rust toolchain (`rustup toolchain list`) and the C++ build tools. Ask before installing.
3. Check the CLI version against the tested range in PROTOCOL.md.
4. Build an empty Tauri window and run it. Only then continue.

## protocol-message

**Use when** adding or changing a message exchanged with `claude.exe`.

1. Capture a real example with a control-only run. Remove account details, paths and text.
2. Save it in `crates/kk-proto/fixtures/<cli version>/`.
3. Add the type in `kk-proto`. New fields are optional, and unknown fields are kept.
4. Add tests for: the fixture, a truncated line, a missing field, an unknown variant.
5. Handle it in the session actor. Add a timeout if it expects a reply.
6. Update PROTOCOL.md and its mark: [run], [seen] or [assumed].

## cli-upgrade

**Use when** Claude Code has a new version.

1. Run the live contract test on the new binary.
2. Compare the `initialize` shape and the control subtypes with the last fixtures.
3. Check three things by hand: a claimed MCP server starts no extra process, claude.ai connectors are still listed, an approval can be allowed and denied.
4. Update fixtures, tested range and PROTOCOL.md in one commit.

## feature

**Use when** building anything listed in FEATURES.md.

1. Read the feature's row, its architecture section and the budgets it can affect.
2. Decide which process and which crate own the state. It is the host unless it is purely visual.
3. Define the messages in `kk-ipc`, then build the host side with tests, then the interface.
4. Cover the states: loading, empty, error, session asleep, host restarting.
5. Check with the keyboard only, with Urdu text, and in both themes.
6. Run the "Done when" check in the real app.

## mcp-pool

**Use when** a server misbehaves in the shared pool, or when changing the pool.

1. Set that server to Native. If the problem remains, the pool is not the cause.
2. Try Per session. If that fixes it, the server keeps state per client: add it to the built-in list with a reason.
3. If not, record the messages on both sides of the pool and compare them with a direct connection. Check ids, progress tokens, cancellation and requests from server to client.
4. Any fix must pass the 10-session interleaving test.

## measure-memory

**Use when** a change may affect memory, and before every release.

1. Use a release build. Let it settle for 60 seconds.
2. Measure **private** memory for the whole process tree: UI, WebView2, host, sessions, MCP servers. Working set counts shared pages several times and misleads.
3. Compare with PROJECT.md §5 in these cases: 1 pane, 4 panes, 10 projects with 3 live, all asleep, minimised.
4. Record the result with date, version and case. Over budget means not finished.

## crash-triage

**Use when** something crashed, hung or left processes behind.

1. Identify which process failed, from ARCHITECTURE §2.
2. Read its log, the last 64 KB of the session's stderr, and the watchdog record.
3. Reproduce it with the fake CLI and add that script as a test before fixing.
4. Check that recovery worked as the table says. If it did not, that is a second bug.

## security-check

**Use when** touching approvals, rendering, the pipe, desktop control or process start.

1. Can model output cause an action without an approval? Can it run script in the page?
2. Does any failure lead to "allowed"?
3. Can another Windows user, or a web page reach the host?
4. Can a secret reach a log, the database, a crash dump or a command line?
5. Does anything from an untrusted folder start before the trust question?

## release

1. All tests, the live contract test and the budget run pass.
2. Fault injection and the 24-hour soak pass.
3. Build the installer, and check its size.
4. Install over the previous version with existing data, then uninstall. User settings stay unless the user chooses to remove them.
