// The terminal part of a pane. Loaded on first use, because xterm.js is large.
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { WebglAddon } from "@xterm/addon-webgl";
import { type ILink, type IMarker, type ITheme, Terminal as Xterm } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { For, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";

import { openLink } from "./Markdown";
import { knownPaths, openNamed } from "./files";
import { chordOf, chosenKeys, commandsFor, isLetter } from "./keys";
import {
  addToMessage,
  change,
  closeTerminal,
  hidePane,
  hideTool,
  sessionFor,
  split,
} from "./actions";
import type { Shell } from "./generated/Shell";
import type { Terminal } from "./generated/Terminal";
import type { Leaf } from "./layout";
import { Icon, IconButton, Menu } from "./parts";
import { type Theme, call, focused, isDark, panes, projectOf, state, themeFor } from "./store";
import {
  type Piece,
  answers,
  defaultShell,
  listShells,
  openShell,
  rememberShell,
  watchTerminal,
} from "./terminals";
import { plain, rightToLeft, t } from "./text";

const FONT = { fontFamily: 'Consolas, "Courier New", monospace', fontSize: 13 };
/** Roughly one character, to ask for a fitting size before anything is drawn. */
const CELL = { width: 7.2, height: 15.5 };
/** Output is confirmed in steps of this size. The host waits at 512 KB. */
const CONFIRM = 64 * 1024;
const MAX_SENT_LINES = 120;

// The colours of VS Code's terminal.
const DARK: ITheme = {
  background: "#181818",
  foreground: "#cccccc",
  cursor: "#cccccc",
  cursorAccent: "#181818",
  selectionBackground: "#264f78",
  black: "#000000",
  red: "#cd3131",
  green: "#0dbc79",
  yellow: "#e5e510",
  blue: "#2472c8",
  magenta: "#bc3fbc",
  cyan: "#11a8cd",
  white: "#e5e5e5",
  brightBlack: "#666666",
  brightRed: "#f14c4c",
  brightGreen: "#23d18b",
  brightYellow: "#f5f543",
  brightBlue: "#3b8eea",
  brightMagenta: "#d670d6",
  brightCyan: "#29b8db",
  brightWhite: "#e5e5e5",
};
const LIGHT: ITheme = {
  background: "#f8f8f8",
  foreground: "#3b3b3b",
  cursor: "#005fb8",
  cursorAccent: "#f8f8f8",
  selectionBackground: "#add6ff",
  black: "#000000",
  red: "#cd3131",
  green: "#107c10",
  yellow: "#949800",
  blue: "#0451a5",
  magenta: "#bc05bc",
  cyan: "#0598bc",
  white: "#555555",
  brightBlack: "#666666",
  brightRed: "#cd3131",
  brightGreen: "#14ce14",
  brightYellow: "#b5ba00",
  brightBlue: "#0451a5",
  brightMagenta: "#bc05bc",
  brightCyan: "#0598bc",
  brightWhite: "#a5a5a5",
};

/** The side colour of the themes that have their own. */
const SIDE: Partial<Record<Theme, string>> = {
  warm: "#1b1a18", paper: "#f3f1ea", midnight: "#0a111a", graphite: "#242424", nord: "#272c36",
  solarized: "#00252e", forest: "#141b19", dracula: "#21222c", monokai: "#1e1f1c", plum: "#1e1623",
  onedark: "#21252b", tokyo: "#16161e", mocha: "#181825", gruvbox: "#1d2021", rosepine: "#131220", ayu: "#191e2a",
  dimmed: "#1c2128",
};

/** The terminal stands on the side colour of the theme in use. */
function colors(project?: string): ITheme {
  const base = isDark(project) ? DARK : LIGHT;
  const side = SIDE[themeFor(project)] ?? base.background;
  return { ...base, background: side, cursorAccent: side };
}

const ADDRESS = /https?:\/\/[^\s"'<>`]+[^\s"'<>`.,;:!?)\]}]/g;

/** Something that can be a path with an ending, with an optional line: `src/a.ts:12:5`. */
const PATH = /(?:[a-z]:)?[\w@.~\-\\/+[\]]*[\w\-\])]\.\w{1,10}(?::\d+(?::\d+)?|\(\d+(?:,\d+)?\))?/gi;

/** A line as the program wrote it, which can fill several rows. */
function wholeLine(xterm: Xterm, row: number) {
  const buffer = xterm.buffer.active;
  let first = row;
  while (first > 0 && buffer.getLine(first)?.isWrapped) first--;
  let text = "";
  for (let at = first; at === first || buffer.getLine(at)?.isWrapped; at++) {
    text += buffer.getLine(at)?.translateToString(false) ?? "";
  }
  return { first, text };
}

/** What the user selected, or the last lines on screen. */
function lastOutput(xterm: Xterm): string {
  if (xterm.hasSelection()) return xterm.getSelection();
  const buffer = xterm.buffer.active;
  const lines: string[] = [];
  for (let row = buffer.baseY + buffer.cursorY; row >= 0 && lines.length < MAX_SENT_LINES; row--) {
    const { first, text } = wholeLine(xterm, row);
    lines.unshift(text.trimEnd());
    row = first;
  }
  return lines.join("\n").trim();
}

/** A command that ended with an error. */
type Failed = { command: string; code: number; output: string };
/** Ended by the user with Ctrl+C, which is not a problem to solve. */
const STOPPED = [130, -1073741510, 3221225786];

/** Reads the marks that shells make around their prompt, see `shells.rs` in kk-term. */
function watchCommands(xterm: Xterm, tell: (failed: Failed | null) => void) {
  let typed: { marker: IMarker; column: number } | null = null;
  xterm.parser.registerOscHandler(133, (data) => {
    const [kind, code] = data.split(";");
    const buffer = xterm.buffer.active;
    if (kind === "B") {
      typed?.marker.dispose();
      const marker = xterm.registerMarker(0);
      typed = marker && { marker, column: buffer.cursorX };
    }
    if (kind !== "D" || !typed) return true;
    const { marker, column } = typed;
    typed = null;
    const row = marker.line;
    marker.dispose();
    if (row < 0) return true;
    const { text } = wholeLine(xterm, row);
    const command = text.slice(column).trim();
    // Enter alone shows the prompt again, with the code of the command before.
    if (!command) return true;
    const value = Number(code);
    if (!value || STOPPED.includes(value)) return tell(null), true;
    const lines: string[] = [];
    let next = row + 1;
    while (buffer.getLine(next)?.isWrapped) next++;
    for (let at = buffer.baseY + buffer.cursorY; at >= next && lines.length < MAX_SENT_LINES; at--) {
      const whole = wholeLine(xterm, at);
      lines.unshift(whole.text.trimEnd());
      at = whole.first;
    }
    tell({ command, code: value, output: lines.join("\n").trim() });
    return true;
  });
}

type Handle = { text: () => string; focus: () => void };

function Screen(props: { id: number; project: string; label: string; onReady: (handle: Handle) => void; onCommand: (failed: Failed | null) => void }) {
  let box!: HTMLDivElement;
  const [searching, setSearching] = createSignal(false);
  const search = new SearchAddon();
  let xterm!: Xterm;

  const send = (text: string) =>
    // A terminal that has just ended cannot receive anything, which is not worth a message.
    call({ call: "writeTerminal", terminal: props.id, text }).catch(() => {});

  const copy = () => {
    void navigator.clipboard.writeText(xterm.getSelection());
    xterm.clearSelection();
  };
  const paste = () => void navigator.clipboard.readText().then((text) => xterm.paste(text));

  /** Returns whether xterm.js should handle the key. */
  const key = (event: KeyboardEvent) => {
    if (event.type !== "keydown") return true;
    const { ctrlKey: ctrl, shiftKey: shift, altKey: alt, code } = event;
    const chord = chordOf(event);
    // What the user chose goes before everything.
    if (!isLetter(event) && commandsFor(chord).some((id) => chosenKeys()[id])) return false;
    if (!ctrl || alt) return true;
    const own = (run: () => void) => {
      event.preventDefault();
      event.stopPropagation();
      run();
      return false;
    };
    if (code === "KeyC" && xterm.hasSelection()) return own(copy);
    if (code === "KeyC" && shift) return own(() => {});
    // The browser turns this into a paste.
    if (code === "KeyV") return false;
    if (code === "KeyF" && !shift && xterm.buffer.active.type === "normal") {
      return own(() => setSearching(true));
    }
    // These belong to the window. All other keys with Ctrl belong to the shell.
    const ours = commandsFor(chord).length && !/^Ctrl\+[A-Z]$/.test(chord);
    return !(shift || ours || /^Digit[1-9]$/.test(code));
  };

  onMount(() => {
    xterm = new Xterm({
      ...FONT,
      allowProposedApi: true,
      cursorBlink: true,
      scrollback: 5000,
      theme: colors(props.project),
      minimumContrastRatio: 4.5,
      rightClickSelectsWord: false,
      screenReaderMode: false,
      windowsPty: { backend: "conpty", buildNumber: 22621 },
    });
    const fit = new FitAddon();
    xterm.loadAddon(fit);
    xterm.loadAddon(search);
    xterm.attachCustomKeyEventHandler(key);
    xterm.open(box);
    xterm.textarea?.setAttribute("aria-label", props.label);
    try {
      const webgl = new WebglAddon();
      // Without the graphics card, xterm.js draws with ordinary page elements.
      webgl.onContextLoss(() => webgl.dispose());
      xterm.loadAddon(webgl);
    } catch {
      // Same.
    }

    const resize = () => box.clientWidth > 0 && box.clientHeight > 0 && fit.fit();
    let resized: ReturnType<typeof setTimeout> | undefined;
    const tellSize = () => {
      const { cols: columns, rows } = xterm;
      call({ call: "resizeTerminal", terminal: props.id, columns, rows }).catch(() => {});
    };
    resize();
    tellSize();
    xterm.onResize(() => {
      clearTimeout(resized);
      resized = setTimeout(tellSize, 60);
    });
    const observer = new ResizeObserver(resize);
    observer.observe(box);

    let silent = false;
    let confirmed = 0;
    const draw = ({ reset, old, end, bytes }: Piece) => {
      if (reset) {
        confirmed = 0;
        xterm.reset();
      }
      // Programs ask terminals questions. In output that is shown again, they are already answered.
      xterm.write("", () => (silent = old));
      xterm.write(bytes, () => {
        silent = false;
        if (end - confirmed < CONFIRM) return;
        confirmed = end;
        call({ call: "seenTerminal", terminal: props.id, to: end }).catch(() => {});
      });
    };
    xterm.onData((text) => {
      const typing = document.activeElement === xterm.textarea;
      if (!silent && (typing || answers(props.id, draw))) void send(text);
    });
    watchCommands(xterm, props.onCommand);
    const stop = watchTerminal(props.id, draw);

    xterm.registerLinkProvider({
      provideLinks(row, give) {
        const { first, text } = wholeLine(xterm, row - 1);
        const place = (at: number) => ({
          x: (at % xterm.cols) + 1,
          y: first + Math.floor(at / xterm.cols) + 1,
        });
        const link = (found: RegExpExecArray, open: (text: string) => void): ILink => ({
          text: found[0],
          range: { start: place(found.index), end: place(found.index + found[0].length - 1) },
          activate: (event, text) => event.ctrlKey && open(text),
          hover: () => (box.title = t("ctrlClick")),
          leave: () => box.removeAttribute("title"),
        });
        const here = ({ range }: ILink) => range.start.y <= row && range.end.y >= row;
        const addresses = [...text.matchAll(ADDRESS)].map((found) => link(found, openLink));
        const paths = [...text.replace(ADDRESS, (address) => " ".repeat(address.length)).matchAll(PATH)]
          .slice(0, 50);
        if (!paths.length) return give(addresses.filter(here));
        // Only what really is a file of the project becomes a link.
        void knownPaths(props.project, paths.map(([text]) => text)).then((known) => {
          const open = (text: string) => void openNamed(props.project, text);
          const files = paths.filter(([text]) => known.has(text)).map((found) => link(found, open));
          give([...addresses, ...files].filter(here));
        });
      },
    });

    const part = box.closest(".terminal-part");
    const dropped = (event: Event) => {
      event.stopPropagation();
      const paths = (event as CustomEvent<string[]>).detail;
      xterm.paste(paths.map((path) => (/[\s&()]/.test(path) ? `"${path}"` : path)).join(" "));
      xterm.focus();
    };
    part?.addEventListener("files", dropped);
    props.onReady({ text: () => lastOutput(xterm), focus: () => xterm.focus() });
    createEffect(() => (xterm.options.theme = colors(props.project)));
    onCleanup(() => {
      part?.removeEventListener("files", dropped);
      clearTimeout(resized);
      observer.disconnect();
      stop();
      xterm.dispose();
    });
  });

  const find = (text: string, back = false, typing = false) => {
    if (back) search.findPrevious(text);
    else search.findNext(text, { incremental: typing });
  };
  const closeSearch = () => {
    setSearching(false);
    xterm.focus();
  };

  return (
    <div class="terminal" dir="ltr">
      <div
        ref={box}
        class="terminal-screen"
        onContextMenu={(event) => {
          event.preventDefault();
          if (xterm.hasSelection()) copy();
          else paste();
        }}
      />
      <Show when={searching()}>
        <div class="find" dir={rightToLeft() ? "rtl" : "ltr"}>
          <input
            type="text"
            dir="auto"
            ref={(input) => requestAnimationFrame(() => input.focus())}
            placeholder={t("search")}
            aria-label={t("search")}
            onInput={(event) => find(event.currentTarget.value, false, true)}
            onKeyDown={(event) => {
              if (event.key === "Enter") find(event.currentTarget.value, !event.shiftKey);
              else if (event.key === "Escape") closeSearch();
              else return;
              event.preventDefault();
              event.stopPropagation();
            }}
          />
          <IconButton icon="close" label={t("close")} onClick={closeSearch} />
        </div>
      </Show>
    </div>
  );
}

const nameOf = (terminal: Terminal) => plain(terminal.title ?? terminal.name);

export default function TerminalPart(props: { leaf: Leaf }) {
  let part!: HTMLDivElement;
  const project = () => projectOf(props.leaf)?.id ?? "";
  const all = createMemo(() => state.terminals.filter((one) => one.project === project()));
  const current = createMemo(() => all().find((one) => one.id === props.leaf.terminal));
  const shown = createMemo(() => current()?.id);
  const [shells, setShells] = createSignal<Shell[]>([]);
  const [opening, setOpening] = createSignal(false);
  let screen: Handle | undefined;

  const choose = (terminal: number | null) => change(props.leaf.id, { terminal });
  const size = () => ({
    columns: Math.max(20, Math.floor((part.clientWidth - 24) / CELL.width)),
    rows: Math.max(5, Math.floor((part.clientHeight - 40) / CELL.height)),
  });
  const open = async (shell = defaultShell(), beside = false) => {
    if (opening()) return;
    setOpening(true);
    const id = await openShell(project(), shell, null, size());
    setOpening(false);
    if (id === undefined) return;
    if (beside) split({ project: project(), tools: ["terminal"], hidden: ["tree", "chat"], terminal: id }, "right", props.leaf.id);
    else choose(id);
  };

  /** Another terminal of this project, best one that no other pane shows. */
  const another = () => {
    const taken = panes()
      .filter((pane) => pane.id !== props.leaf.id && pane.tools.includes("terminal"))
      .map((pane) => pane.terminal);
    return all().find((one) => !taken.includes(one.id))?.id;
  };
  onMount(() => {
    if (current()) return;
    const free = another();
    if (free === undefined) void open();
    else choose(free);
  });
  // When the shown terminal goes, show the next one, or go back to the rest of the pane.
  createEffect(
    on(shown, (now, before) => {
      if (now !== undefined || before === undefined || props.leaf.terminal !== before) return;
      const next = another() ?? all()[0]?.id;
      if (next !== undefined) return choose(next);
      choose(null);
      const { id, tools, files, hidden } = props.leaf;
      const more = tools.length > 1 || files.length || !hidden.includes("chat") || !hidden.includes("tree");
      if (more) hideTool(id, "terminal");
      else hidePane(id);
    }),
  );

  const [failed, setFailed] = createSignal<Failed | null>(null);
  createEffect(on(shown, () => setFailed(null)));
  const fix = ({ command, code, output }: Failed) => {
    const session = sessionFor(props.leaf);
    if (!session) return;
    const what = `\`\`\`\n> ${command}\n${output}\n\`\`\``;
    addToMessage(session, `${t("commandPrompt", { n: code })}\n${what}\n`);
    setFailed(null);
  };
  const sendToClaude = () => {
    const text = screen?.text();
    const session = text && sessionFor(props.leaf);
    if (session) addToMessage(session, `${t("terminalOutput")}\n\`\`\`\n${text}\n\`\`\`\n`);
  };

  return (
    <div ref={part} class="part terminal-part">
      <div class="strip">
        <div class="strip-tabs" role="tablist">
          <For each={all().map((one) => one.id)}>
            {(id) => {
              const terminal = () => all().find((one) => one.id === id);
              return (
                <div class="strip-tab" classList={{ chosen: id === props.leaf.terminal }}>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={id === props.leaf.terminal}
                    title={terminal()?.title ?? terminal()?.name}
                    onClick={() => choose(id)}
                    onAuxClick={(event) => event.button === 1 && closeTerminal(id)}
                  >
                    <Show when={terminal()?.running}>
                      <span class="dot active" />
                    </Show>
                    <span class="strip-name" dir="auto">
                      {terminal() && nameOf(terminal()!)}
                    </span>
                  </button>
                  <IconButton icon="close" label={t("closeTerminal")} onClick={() => closeTerminal(id)} />
                </div>
              );
            }}
          </For>
        </div>
        <IconButton icon="plus" label={t("newTerminal")} onClick={() => void open()} />
        <Menu
          label={t("chooseShell")}
          onOpen={() => void listShells().then(setShells)}
          items={() =>
            shells().map((shell, index) => ({
              label: shell.name,
              checked: defaultShell() === shell.id || (!defaultShell() && index === 0),
              run: () => {
                rememberShell(shell.id);
                void open(shell.id);
              },
            }))
          }
        >
          <Icon name="chevron" />
        </Menu>
        <span class="space" />
        <Show when={current()?.address}>
          {(address) => (
            <button
              type="button"
              class="server"
              title={t("openServer", { n: address() })}
              onClick={() => openLink(address())}
            >
              <Icon name="globe" />
              <span dir="ltr">{address().replace(/^https?:\/\//, "")}</span>
            </button>
          )}
        </Show>
        <Show when={failed()}>
          {(failed) => (
            <button
              type="button"
              class="fix"
              title={t("commandFailed", { name: plain(failed().command.slice(0, 100)), n: failed().code })}
              onClick={() => fix(failed())}
            >
              <Icon name="spark" />
              {t("fixWithClaude")}
            </button>
          )}
        </Show>
        <IconButton icon="chat" label={t("sendToClaude")} onClick={sendToClaude} />
        <IconButton icon="right" label={t("splitTerminal")} onClick={() => void open(undefined, true)} />
      </div>
      <Show when={shown()} keyed>
        {(id) => (
          <Screen
            id={id}
            project={project()}
            label={t("toolTerminal")}
            onCommand={setFailed}
            onReady={(handle) => {
              screen = handle;
              if (focused() === props.leaf.id) handle.focus();
            }}
          />
        )}
      </Show>
      <Show when={current()?.ended != null}>
        <div class="ended" role="status">
          <span>{t("terminalEnded", { n: current()?.ended ?? 0 })}</span>
          <button type="button" class="link" onClick={() => closeTerminal(props.leaf.terminal ?? 0)}>
            {t("close")}
          </button>
          <button type="button" class="link" onClick={() => void open()}>
            {t("newTerminal")}
          </button>
        </div>
      </Show>
    </div>
  );
}
