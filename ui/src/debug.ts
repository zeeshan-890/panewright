// What the window knows about debugged programs and breakpoints. The views are in DebugView.tsx,
// the editor's side is in points.ts.
import { createMemo, createRoot, createSignal } from "solid-js";
import { createStore } from "solid-js/store";

import { addToMessage, paneOf, sessionFor } from "./actions";
import { type Place, isOutside, keyOf, openFile, remembered, treeProject } from "./files";
import type { Breakpoint } from "./generated/Breakpoint";
import type { DebugAct } from "./generated/DebugAct";
import type { DebugAsk } from "./generated/DebugAsk";
import type { DebugConfig } from "./generated/DebugConfig";
import type { DebugFrame } from "./generated/DebugFrame";
import type { DebugKind } from "./generated/DebugKind";
import type { DebugOutput } from "./generated/DebugOutput";
import type { DebugSession } from "./generated/DebugSession";
import type { DebugValue } from "./generated/DebugValue";
import type { OutputKind } from "./generated/OutputKind";
import { readDiff } from "./git";
import { attempt, call, focused, onOutput, onState, panes, project, projectOf, state } from "./store";
import { t } from "./text";

// ----- programs -----

export const isLive = (one: DebugSession) => one.phase !== "ended";
const [chosen, setChosen] = createSignal<number>();
/** The program whose state is shown: the one the user chose, or the newest of this project. */
export const program = createRoot(() =>
  createMemo((): DebugSession | undefined => {
    const own = state.debug.filter((one) => one.project === treeProject()?.id);
    return own.find((one) => one.id === chosen()) ?? own.findLast(isLive) ?? own.at(-1);
  }),
);
export const choose = setChosen;
export const isPaused = () => program()?.phase === "paused";

/** Changes when values that were read before are old. */
const [writes, setWrites] = createSignal(0);
export const round = () => `${program()?.id}:${program()?.pauses}:${isPaused()}:${writes()}`;

export const act = (what: DebugAct, one = program()) => {
  if (one) void attempt({ call: "debugAct", session: one.id, act: what });
};
export const ask = <T>(what: DebugAsk): Promise<T> => {
  const session = program()?.id;
  if (session === undefined) return Promise.reject(t("ended"));
  return call<T>({ call: "debugAsk", session, ask: what });
};

// ----- frames -----

const [picked, setPicked] = createSignal<{ round: string; frame: string }>();
/** Where the user most likely wants to look: their own code, unless they stepped into other code. */
const usual = ({ frames, reason }: DebugSession): DebugFrame | undefined => {
  const top = frames.find((frame) => frame.path);
  return reason === "step" ? top : (frames.find((frame) => frame.path && !frame.quiet) ?? top ?? frames[0]);
};
export const frame = (): DebugFrame | undefined => {
  const now = program();
  if (now?.phase !== "paused") return undefined;
  const own = picked()?.round === round() ? now.frames.find((one) => one.id === picked()?.frame) : undefined;
  return own ?? usual(now);
};

/** Shows a line without taking the focus from a message that the user writes. */
function reveal(id: string, { path, line }: DebugFrame, quiet: boolean) {
  if (!path) return;
  const fits = panes().filter((leaf) => projectOf(leaf)?.id === id && leaf.tools.includes("code"));
  const shows = fits.find((leaf) => leaf.file?.toLowerCase() === path.toLowerCase());
  openFile({ project: id, path }, { line, pane: (shows ?? fits[0])?.id, near: true, quiet });
}
export function showFrame(wanted: DebugFrame) {
  const now = program();
  if (!now) return;
  setPicked({ round: round(), frame: wanted.id });
  reveal(now.project, wanted, false);
}

const seen = new Map<number, number>();
const isTyping = () => {
  const element = document.activeElement;
  return !!element?.closest(".composer, .sidebar, .console, .terminal-part, dialog");
};
onState((next) => {
  for (const one of next.debug) {
    if (one.phase !== "paused" || seen.get(one.id) === one.pauses) continue;
    seen.set(one.id, one.pauses);
    const place = usual(one);
    // After the new state is in place.
    queueMicrotask(() => {
      if (one.project === treeProject()?.id) setChosen(one.id);
      if (place) reveal(one.project, place, isTyping());
    });
  }
  for (const id of seen.keys()) if (!next.debug.some((one) => one.id === id)) seen.delete(id);
  for (const id of consoles.keys()) if (!next.debug.some((one) => one.id === id)) consoles.delete(id);
});

// ----- what can be started -----

type Known = { list: DebugConfig[] | null; installing?: DebugKind };
const [configs, setConfigs] = createStore<Record<string, Known | undefined>>({});
export const configsOf = (id: string | undefined) => (id ? configs[id] : undefined);

/** The file of a project that the user looks at. */
export function activeFile(id: string): string | null {
  const own = panes().filter((leaf) => projectOf(leaf)?.id === id && leaf.tools.includes("code"));
  const leaf = own.find((one) => one.id === focused()) ?? own[0];
  return leaf?.file && !readDiff(leaf.file) && !isOutside(leaf.file) ? leaf.file : null;
}

let asked = 0;
export async function loadConfigs(id: string): Promise<DebugConfig[]> {
  if (!project(id)?.trusted) return [];
  const now = ++asked;
  const list = (await attempt<DebugConfig[]>({ call: "debugConfigs", project: id, path: activeFile(id) })) ?? [];
  if (now === asked) setConfigs(id, (old) => ({ ...old, list }));
  return list;
}

const [favourites, setFavourites] = remembered<string>("debugConfigs", "{}");
const favourite = (id: string): string | undefined => {
  try {
    return (JSON.parse(favourites()) as Record<string, string>)[id];
  } catch {
    return undefined;
  }
};
export function pickConfig(id: string, config: string) {
  const kept = Object.fromEntries(state.projects.map((one) => [one.id, favourite(one.id)]));
  setFavourites(JSON.stringify({ ...kept, [id]: config }));
}
/** What F5 starts: the last choice, the project's own configuration, or the open file. */
export const configOf = (id: string, list = configsOf(id)?.list ?? []): DebugConfig | undefined =>
  list.find((one) => one.id === favourite(id)) ?? list[0];

let showView = () => {};
/** The window tells how to bring the debugger's view to the front. */
export const onShowDebug = (show: () => void) => (showView = show);

const savers: ((id: string) => Promise<boolean>)[] = [];
/** The editor saves open files before a program starts. */
export const onStart = (save: (id: string) => Promise<boolean>) => savers.push(save);

export async function start(id = treeProject()?.id) {
  if (!id) return;
  if (!project(id)?.trusted) return showView();
  const config = configOf(id, await loadConfigs(id));
  showView();
  // The view says what is missing and offers to install it.
  if (!config || config.missing) return;
  for (const save of savers) if (!(await save(id))) return;
  const request = { call: "startDebug", project: id, config: config.id, path: activeFile(id) } as const;
  const session = await attempt<number>(request);
  if (session !== undefined) setChosen(session);
}

export async function install(id: string, kind: DebugKind) {
  setConfigs(id, (old) => ({ list: null, ...old, installing: kind }));
  await attempt({ call: "installDebugger", project: id, kind });
  setConfigs(id, (old) => ({ list: null, ...old, installing: undefined }));
  await loadConfigs(id);
}

export function continueOrStart() {
  const now = program();
  if (now?.phase === "paused") act({ act: "continue" });
  else if (!now || !isLive(now)) void start();
}

// ----- what programs write -----

export type Line = { kind: OutputKind; text: string };
const MAX_LINES = 5000;
const MAX_WIDTH = 4000;
type Console = { lines: Line[]; open: boolean };
// Plain lists with one signal, because a program can write very much.
const consoles = new Map<number, Console>();
const [written, setWritten] = createSignal(0, { equals: false });

function write(to: Console, { kind, text }: DebugOutput) {
  const parts = text.split("\n");
  parts.forEach((part, at) => {
    const last = to.lines.at(-1);
    if (at === 0 && to.open && last?.kind === kind) last.text = (last.text + part).slice(0, MAX_WIDTH);
    else if (at < parts.length - 1 || part) to.lines.push({ kind, text: part.slice(0, MAX_WIDTH) });
  });
  to.open = parts.at(-1) !== "";
  if (to.lines.length > MAX_LINES) to.lines.splice(0, to.lines.length - MAX_LINES);
}
onOutput(({ session, reset, list }) => {
  const to = (!reset && consoles.get(session)) || { lines: [], open: false };
  consoles.set(session, to);
  for (const output of list) write(to, output);
  setWritten(0);
});
export const linesOf = (id: number | undefined): Line[] => {
  written();
  return [...(consoles.get(id ?? -1)?.lines ?? [])];
};
export function clearConsole(id: number) {
  consoles.set(id, { lines: [], open: false });
  setWritten(0);
}

/** Evaluates what the user typed. The host writes the question and the answer into the console. */
export async function evaluate(text: string) {
  await ask<DebugValue>({ ask: "evaluate", frame: frame()?.id ?? null, text, show: true }).catch(() => {});
  // It may have changed something.
  setWrites(writes() + 1);
}
export async function setValue(parent: string, name: string, text: string) {
  const session = program()?.id;
  if (session === undefined) return;
  await attempt({ call: "debugAsk", session, ask: { ask: "set", parent, name, text } });
  setWrites(writes() + 1);
}

/** Puts what went wrong into the message of a session of the project. */
export function askClaude() {
  const now = program();
  const session = now && sessionFor(paneOf(now.project));
  if (!now || !session) return;
  const frames = now.frames.slice(0, 15).map((one) => `- ${one.name} ${one.path ? `${one.path}:${one.line}` : ""}`);
  const output = linesOf(now.id).slice(-40).map((line) => line.text);
  const parts = [
    `${t("debugPrompt", { name: now.name })}${now.note ? ` ${now.note}` : ""}`,
    ...(isPaused() && frames.length ? [`${t("callStack")}:\n${frames.join("\n")}`] : []),
    ...(output.length ? [`\`\`\`\n${output.join("\n")}\n\`\`\``] : []),
  ];
  addToMessage(session, `${parts.join("\n")}\n`);
}

// ----- watched expressions -----

/** For every project its own, because another language may not even survive them. */
const [watchText, setWatchText] = remembered<string>("debugWatches", "{}");
const MAX_WATCHED = 50;
const allWatches = (): Record<string, unknown> => {
  try {
    return (JSON.parse(watchText()) ?? {}) as Record<string, unknown>;
  } catch {
    return {};
  }
};
export const watches = createRoot(() =>
  createMemo((): string[] => {
    const list = allWatches()[treeProject()?.id ?? ""];
    return Array.isArray(list) ? list.filter((one) => typeof one === "string") : [];
  }),
);
function setWatches(list: string[]) {
  const id = treeProject()?.id;
  const kept = Object.entries(allWatches()).filter(([id]) => project(id));
  if (id) setWatchText(JSON.stringify({ ...Object.fromEntries(kept), [id]: list.slice(-MAX_WATCHED) }));
}
export function watch(text: string) {
  if (text && !watches().includes(text)) setWatches([...watches(), text]);
}
export const unwatch = (text: string) => setWatches(watches().filter((one) => one !== text));

// ----- breakpoints -----

// The same endings as the debuggers in kk-dap.
const DEBUGGED = /\.(py|pyw|js|mjs|cjs|jsx|ts|mts|cts|tsx|rs|c|h|cc|cpp|cxx|hpp|hh|vue|svelte)$/i;
export const canPause = (place: Place) => DEBUGGED.test(place.path);

const grouped = createRoot(() =>
  createMemo(() => {
    const all = new Map<string, Breakpoint[]>();
    for (const point of state.breakpoints) {
      const key = keyOf(point);
      const list = all.get(key);
      if (list) list.push(point);
      else all.set(key, [point]);
    }
    return all;
  }),
);
const NONE: Breakpoint[] = [];
export const breakpointsOf = (place: Place) => grouped().get(keyOf(place)) ?? NONE;

/** What was asked for but is not in the state yet, so that fast clicks build on each other. */
const wanted = new Map<string, Breakpoint[]>();
let last: Promise<unknown> = Promise.resolve();

/** Replaces the breakpoints of a file. One call after the other, because they could overtake. */
export function setBreakpoints(place: Place, change: (list: Breakpoint[]) => Breakpoint[]) {
  const key = keyOf(place);
  const changed = change(wanted.get(key) ?? breakpointsOf(place));
  const byLine = new Map(changed.map((point) => [point.line, point]));
  const breakpoints = [...byLine.values()].sort((a, b) => a.line - b.line);
  wanted.set(key, breakpoints);
  const { project, path } = place;
  last = last
    .then(() => attempt({ call: "setBreakpoints", project, path, breakpoints }))
    .then(() => setTimeout(() => wanted.get(key) === breakpoints && wanted.delete(key), 500));
}

export const newPoint = (place: Place, line: number, more: Partial<Breakpoint> = {}): Breakpoint => ({
  ...place,
  line,
  enabled: true,
  condition: null,
  log: null,
  refused: false,
  ...more,
});
export const toggleBreakpoint = (place: Place, line: number) =>
  setBreakpoints(place, (list) =>
    list.some((point) => point.line === line)
      ? list.filter((point) => point.line !== line)
      : [...list, newPoint(place, line)],
  );
export const editBreakpoint = (place: Place, line: number, more: Partial<Breakpoint>) =>
  setBreakpoints(place, (list) => {
    const old = list.find((point) => point.line === line) ?? newPoint(place, line);
    return [...list.filter((point) => point !== old), { ...old, ...more }];
  });
export const removeBreakpoint = (place: Place, line: number) =>
  setBreakpoints(place, (list) => list.filter((point) => point.line !== line));

/** Names that a hover or a right click can ask about: `a.b.c` up to the word. */
export function expressionAt(line: string, column: number): { from: number; to: number } | null {
  for (const match of line.matchAll(/[\p{L}_$][\p{L}\p{N}_$]*(?:(?:\.|::|->)[\p{L}_$][\p{L}\p{N}_$]*)*/gu)) {
    const from = match.index;
    if (column < from || column > from + match[0].length) continue;
    const rest = /^[\p{L}\p{N}_$]*/u.exec(line.slice(column))?.[0].length ?? 0;
    return { from, to: column + rest };
  }
  return null;
}
