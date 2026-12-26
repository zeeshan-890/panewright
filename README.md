# Panewright

A Windows 11 desktop app for running many Claude Code sessions side by side in one window, instead of one VS Code window per project.

The app still calls itself **Karkhana**, its working name, in its window, code and documents.

## What it does

- **Panes per project:** chat, files and editor, terminal, git and debugger.
- **One list of what needs you:** approvals and questions from every session.
- **Less memory:** sessions share local MCP servers, and idle sessions sleep until you write to them. On the PC it was built on, one idle session dropped from 892 MB to 167 MB.
- **Sessions outlive the window:** they run in a separate process, so closing or crashing the window does not stop them.

It drives the official, unmodified `claude.exe` with your own sign-in, and never reads your Claude credentials.

## Status

In development and used on one PC so far. Some parts are untested, and there is no installer to download. See the build status in [PROJECT.md](PROJECT.md).

## Build

You need Windows 11, Rust 1.100 or later (MSVC), the Microsoft C++ build tools, Node.js, and Claude Code 2.1.353 or later.

```powershell
npm --prefix ui ci
.\dev.ps1
```

This builds the app and starts it.

## Documents

[Features](FEATURES.md) · [Architecture](ARCHITECTURE.md) · [How it talks to the CLI](PROTOCOL.md) · [Rules for contributors and agents](AGENTS.md)

## License

[Apache License 2.0](LICENSE). Icons are [Codicons](https://github.com/microsoft/vscode-codicons) by Microsoft, CC BY 4.0.

This is an unofficial project. It is not made or endorsed by Anthropic. Claude and Claude Code are trademarks of Anthropic.
