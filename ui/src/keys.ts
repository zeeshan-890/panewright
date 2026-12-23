// Keyboard shortcuts: the usual ones, which are those of VS Code where it has them, and the user's.
import type { EditorView } from "@codemirror/view";
import { createMemo, createRoot, createSignal } from "solid-js";

import type { Key } from "./text";

/** Where a shortcut works. Those of the editor go before those of the window. */
export type Scope = "window" | "editor" | "debug" | "message";
type Shortcut = [label: Key, keys: string, scope: Scope];

export const SHORTCUTS = {
  palette: ["palette", "Ctrl+Shift+P", "window"],
  openFile: ["openByName", "Ctrl+P", "window"],
  sidebar: ["toggleSidebar", "Ctrl+B", "window"],
  sessions: ["sessions", "", "window"],
  files: ["files", "Ctrl+Shift+E", "window"],
  search: ["searchFiles", "Ctrl+Shift+F", "window"],
  git: ["sourceControl", "Ctrl+Shift+G", "window"],
  problems: ["problems", "", "window"],
  debug: ["debug", "Ctrl+Shift+D", "window"],
  terminal: ["toggleTerminal", "Ctrl+`", "window"],
  next: ["nextWaiting", "Ctrl+Shift+Space", "window"],
  approvals: ["approvals", "Ctrl+Shift+A", "window"],
  split: ["splitRight", "Ctrl+\\", "window"],
  zoom: ["zoom", "Ctrl+Shift+M", "window"],
  focusView: ["focusView", "Ctrl+Alt+F", "window"],
  voice: ["voiceCommand", "Ctrl+Alt+Space", "window"],
  dictate: ["dictate", "Ctrl+D", "message"],
  addProject: ["addProject", "", "window"],
  newSession: ["newSession", "", "window"],
  newTerminal: ["newTerminal", "", "window"],
  prompts: ["prompts", "", "window"],
  broadcast: ["broadcast", "", "window"],
  central: ["central", "", "window"],
  actionLog: ["actionLog", "", "window"],
  stopSession: ["stopSession", "", "window"],
  startDebugging: ["startDebugging", "F5", "window"],
  stopDebugging: ["stopDebugging", "Shift+F5", "debug"],
  restartDebugging: ["restartDebugging", "Ctrl+Shift+F5", "debug"],
  pause: ["pause", "F6", "debug"],
  stepOver: ["stepOver", "F10", "debug"],
  stepIn: ["stepIn", "F11", "debug"],
  stepOut: ["stepOut", "Shift+F11", "debug"],
  save: ["save", "Ctrl+S", "editor"],
  closeFile: ["closeFile", "Ctrl+W", "editor"],
  nextFile: ["nextFile", "Ctrl+Tab", "editor"],
  previousFile: ["previousFile", "Ctrl+Shift+Tab", "editor"],
  goToLine: ["goToLine", "Ctrl+G", "editor"],
  find: ["findInFile", "Ctrl+F", "editor"],
  replace: ["replace", "Ctrl+H", "editor"],
  wrap: ["wrapLines", "Alt+Z", "editor"],
  mention: ["mentionLines", "Alt+K", "editor"],
  nextChange: ["nextChange", "Alt+F5", "editor"],
  previousChange: ["previousChange", "Shift+Alt+F5", "editor"],
  back: ["goBack", "Alt+Left", "editor"],
  forward: ["goForward", "Alt+Right", "editor"],
  definition: ["goToDefinition", "F12", "editor"],
  references: ["findReferences", "Shift+F12", "editor"],
  implementations: ["goToImplementations", "Ctrl+F12", "editor"],
  rename: ["renameSymbolShort", "F2", "editor"],
  fix: ["quickFix", "Ctrl+.", "editor"],
  format: ["formatFile", "Shift+Alt+F", "editor"],
  breakpoint: ["toggleBreakpoint", "F9", "editor"],
} satisfies Record<string, Shortcut>;

export type CommandId = keyof typeof SHORTCUTS;
export const COMMANDS = Object.keys(SHORTCUTS) as CommandId[];

/** What the user chose, by command. An empty text means no shortcut. */
export const [chosenKeys, setChosenKeys] = createSignal<Record<string, string>>({});

export const usualKeys = (id: string) =>
  (SHORTCUTS[id as CommandId] as Shortcut | undefined)?.[1] ?? "";
export const keysOf = (id: string) => chosenKeys()[id] ?? usualKeys(id);
/** ` (Ctrl+P)`, for the names of buttons. */
export const hint = (id: CommandId) => (keysOf(id) ? ` (${keysOf(id)})` : "");
export const scopeOf = (id: string): Scope =>
  (SHORTCUTS[id as CommandId] as Shortcut | undefined)?.[2] ?? "window";

const NAMES: Record<string, string> = {
  Backquote: "`",
  Backslash: "\\",
  Period: ".",
  Comma: ",",
  Slash: "/",
  Semicolon: ";",
  Quote: "'",
  BracketLeft: "[",
  BracketRight: "]",
  Minus: "-",
  Equal: "=",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  ArrowUp: "Up",
  ArrowDown: "Down",
};

/** `Ctrl+Shift+P` for a key press, by the place of the key. "" while only Ctrl and such are down. */
export function chordOf(event: KeyboardEvent): string {
  const { code } = event;
  if (!code || /^(Control|Shift|Alt|Meta|OS)/.test(code)) return "";
  const key = NAMES[code] ?? code.replace(/^(Key|Digit)/, "");
  return `${event.ctrlKey ? "Ctrl+" : ""}${event.shiftKey ? "Shift+" : ""}${event.altKey ? "Alt+" : ""}${key}`;
}

/** With AltGr, Windows reports Ctrl and Alt together. Those are letters, not commands. */
export const isLetter = (event: KeyboardEvent) => event.getModifierState("AltGraph");

/** Keys that Karkhana or Windows needs, which cannot be given to commands. */
export const isTaken = (chord: string) =>
  /^(Shift\+)?([A-Z0-9]|[^A-Za-z0-9]|Space|Enter|Tab|Backspace|Delete|Left|Right|Up|Down|Home|End|PageUp|PageDown|Escape)$/.test(chord) ||
  /^Ctrl\+([ACVXYZ]|[1-9])$/.test(chord) ||
  ["Alt+F4", "Alt+Tab", "Ctrl+Shift+Alt+Escape", "Ctrl+Shift+Escape", "Ctrl+Escape"].includes(chord);

const byChord = createRoot(() =>
  createMemo(() => {
    const all = new Map<string, string[]>();
    for (const id of COMMANDS) {
      const keys = keysOf(id);
      if (keys) all.set(keys, [...(all.get(keys) ?? []), id]);
    }
    return all;
  }),
);
export const commandsFor = (chord: string): string[] => (chord && byChord().get(chord)) || [];
/** Other commands with the same keys. Only one of them can work. */
export const conflictsOf = (id: string): string[] =>
  commandsFor(keysOf(id)).filter((other) => other !== id);

// ----- commands of the editor -----
// Only types of the editor are used here: `editorKeys.ts` holds what needs the editor itself.

export type Run = (view: EditorView) => unknown;
export const known = new WeakMap<EditorView, Partial<Record<CommandId, Run>>>();
export const [active, setActive] = createSignal<EditorView | null>(null);

/** The editor that was used last, if it is still on the screen. */
const view = () => (active()?.dom.isConnected ? active() : null);
export const canEdit = (id: CommandId) => !!(view() && known.get(view() as EditorView)?.[id]);
export function runInEditor(id: CommandId) {
  const now = view();
  if (!now) return;
  now.focus();
  known.get(now)?.[id]?.(now);
}
