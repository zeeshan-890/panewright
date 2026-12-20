# Rules for agents working on Karkhana

Karkhana is a Windows 11 desktop app in Rust (Tauri 2) that runs many Claude Code sessions in one window. **Status: in build. See "Build status" in `PROJECT.md` §6.**

## Where things are decided

| Question | File |
|---|---|
| Why, budgets, decisions, build order | `PROJECT.md` |
| What it does and when it is done | `FEATURES.md` |
| Processes, threads, data flow, crates | `ARCHITECTURE.md` |
| Talking to `claude.exe` | `PROTOCOL.md` |
| Step-by-step procedures | `SKILLS.md` |

Read the sections that cover your task before writing code. If code must differ from a document, change the document in the same commit and say why. Do not quietly diverge.

## Rules that must hold

1. **No unbounded anything.** Every channel, buffer, cache and list has a stated limit.
2. **Never block** the UI thread or a Tokio worker. File and process work goes to the blocking pool.
3. **Every child process is in a job object** before it runs. Use `kk-platform`; never call `std::process::Command` directly. The only exception is a window opened for the user (`spawn_detached`).
4. **Every external wait has a timeout.**
5. **No `unwrap`, `expect`, `panic!` or unchecked indexing** outside tests.
6. **`unsafe` only in `kk-platform`,** with a `SAFETY:` comment.
7. **Protocol knowledge stays in `kk-proto` and `kk-claude`.** Unknown messages are kept and shown, never fatal.
8. **Never approve a tool request on a timeout, error or parse failure.**
9. **Never read `.credentials.json`.** Never write to the CLI's transcript files.
10. **Never log** prompts, tool input, environment variables or tokens above `trace`. The action log masks secrets.
11. **Model output is untrusted:** sanitise before showing it.
12. **All user-visible text comes from `ui/src/text.ts`.** The app is in English only, by the user's decision. Do not write, test or fix Urdu or right-to-left until the user asks.

## Code style

- Errors: `thiserror` enums in libraries, with enough context to act on. Show the user what happened and what to do.
- One actor owns each piece of state. Prefer messages to shared locks. Never hold a lock across `.await`.
- Types shared with the UI live in `kk-ipc`, and TypeScript is generated from them. Do not write those types by hand.
- Comments explain reasons that the code cannot show.
- A new dependency needs a reason in the commit message, with its effect on binary size.

## Commands

These apply once the workspace exists (build package 0).

```
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm --prefix ui run check
.\dev.ps1            # quick debug build, then starts the app; build a release only to measure or ship
```

Disk space is tight on this PC. Build only what you need, and do not create extra target folders.

## Definition of done

- The feature's "Done when" check in `FEATURES.md` passes in the running app, not only in tests.
- Failure paths are tested: process killed, no reply, malformed message, disk full where relevant.
- Clippy and tests pass, with no new warnings.
- Memory was measured if the change adds a process, cache or pane content.
- Documents are updated.

Report what you actually ran and saw. If something was not tested, say so.
