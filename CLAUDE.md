# Karkhana

@AGENTS.md

## Working with this user

- Reply in English, in plain words, even when a voice message arrives in Urdu. Switch only if the user asks.
- The user plans completely first, then wants the whole app built in one go. Do not propose a reduced first version. The order in `PROJECT.md` §6 is about dependencies only.
- The user often speaks by voice, so a message can contain misheard words. Work out the likely meaning, and ask only if it changes what you would do.

## Before starting to code

Read the build status in `PROJECT.md` §6. Keep an eye on free disk space. Ask before installing anything more or deleting the user's files.

## Care with live sessions

The user's own Claude sessions and MCP servers run on this PC while you work. When testing:

- Stop only processes you started, by process id. Never stop by name.
- Use `--no-session-persistence` for CLI tests, and send only control requests unless a real model turn is needed, because turns use the user's plan limits.
- Print the shape of CLI replies, not their contents. They include account details.
