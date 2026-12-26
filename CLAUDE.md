# Karkhana

@AGENTS.md

## Before starting to code

Read the build status in `PROJECT.md` §6. Keep an eye on free disk space. Ask before installing anything more or deleting the user's files.

## Care with live sessions

The user's own Claude sessions and MCP servers run on this PC while you work. When testing:

- Stop only processes you started, by process id. Never stop by name.
- Use `--no-session-persistence` for CLI tests, and send only control requests unless a real model turn is needed, because turns use the user's plan limits.
- Print the shape of CLI replies, not their contents. They include account details.
