// What the window knows, and how it talks to the host.
import { Channel, invoke } from "@tauri-apps/api/core";
import { batch, createMemo, createRoot, createSignal } from "solid-js";
import { createStore, produce, reconcile } from "solid-js/store";

import { chosenKeys, setChosenKeys } from "./keys";
import { type Stop, languagesReconnected, problemsChanged } from "./code";
import { filesChanged, filesReconnected, followFiles, found } from "./files";
import type { Call } from "./generated/Call";
import type { CodePlace } from "./generated/CodePlace";
import type { HistoryPage } from "./generated/HistoryPage";
import type { HostEvent } from "./generated/HostEvent";
import type { Item } from "./generated/Item";
import type { Project } from "./generated/Project";
import type { Session } from "./generated/Session";
import type { State } from "./generated/State";
import type { Topic } from "./generated/Topic";
import * as tree from "./layout";
import { draw, reconnected } from "./terminals";
import { t } from "./text";

/** Rows kept per conversation. The host keeps the same number. */
const MAX_ROWS = 2000;
const MAX_OLDER = 4000;

/** Each is light or dark; the warm ones have colours of their own. */
export const THEMES = [
  "system", "dark", "light", "warm", "paper", "midnight", "graphite", "nord", "solarized", "forest",
  "dracula", "monokai", "plum", "onedark", "tokyo", "mocha", "gruvbox", "rosepine", "ayu", "dimmed",
] as const;
export type Theme = (typeof THEMES)[number];
/** The themes whose own colours are dark. */
export const DARK_THEMES: readonly Theme[] = [
  "dark", "warm", "midnight", "graphite", "nord", "solarized", "forest", "dracula", "monokai", "plum",
  "onedark", "tokyo", "mocha", "gruvbox", "rosepine", "ayu", "dimmed",
];
export type Conversation = { items: Item[]; older: Item[]; earlier: number | null };
export type Dialog =
  | { kind: "trust"; project: string }
  | { kind: "saved"; project: string }
  | { kind: "palette" }
  | { kind: "log"; project?: string }
  | { kind: "prompts"; project?: string }
  | { kind: "broadcast" }
  | { kind: "page"; session: string; topic: Topic }
  | { kind: "tasks"; session: string }
  | { kind: "projectTheme"; project: string }
  | { kind: "rename"; session: string }
  | { kind: "rewindTo"; session: string }
  | { kind: "rewind"; session: string; message: string; text: string }
  | { kind: "confirm"; title: string; note: string; action: string; danger?: boolean; run: () => void; other?: { label: string; run: () => void } }
  | { kind: "files" }
  | { kind: "shortcuts" }
  | { kind: "places"; title: string; project: string; places: CodePlace[]; from: Stop }
  | { kind: "branches"; project: string; what: "switch" | "merge" | "delete" }
  | { kind: "pullRequest"; project: string }
  | { kind: "text"; title: string; note: string; action: string; value?: string; optional?: boolean; run: (text: string) => void };
type Message =
  | HostEvent
  | { event: "connection"; problem: string | null }
  | { event: "open"; folder: string }
  | { event: "show"; session: string };

const [state, setState] = createStore<State>({
  projects: [],
  sessions: [],
  terminals: [],
  languages: [],
  debug: [],
  breakpoints: [],
  pauseOn: "uncaught",
  reviews: [],
  layout: null,
  prompts: [],
  desktop: null,
  usage: null,
  memoryMb: 0,
  freeMb: 0,
  sharedServers: 0,
  problem: null,
  arrivals: [],
});
const [conversations, setConversations] = createStore<Record<string, Conversation | undefined>>({});
export { conversations, state };

/** null while everything is fine. */
export const [connection, setConnection] = createSignal<string | null>(null);
export const [loaded, setLoaded] = createSignal(false);
export const [dialog, setDialog] = createSignal<Dialog | null>(null);
export const [toasts, setToasts] = createSignal<{ id: number; text: string; error: boolean }[]>([]);

export const [root, setRoot] = createSignal<tree.Node | null>(null);
export const [focused, setFocused] = createSignal<string | null>(null);
export const [zoomed, setZoomed] = createSignal<string | null>(null);
export const [theme, setTheme] = createSignal<Theme>("system");
const darkWindows = matchMedia("(prefers-color-scheme: dark)");
const [windowsIsDark, setWindowsIsDark] = createSignal(darkWindows.matches);
darkWindows.addEventListener("change", (event) => setWindowsIsDark(event.matches));
/** Projects that wear their own theme; the rest follow the window. */
export const [projectThemes, setProjectThemes] = createSignal<Record<string, Theme>>({});
export const themeFor = (projectId?: string): Theme => (projectId && projectThemes()[projectId]) || theme();
export const isDark = (projectId?: string) => {
  const own = themeFor(projectId);
  return own === "system" ? windowsIsDark() : DARK_THEMES.includes(own);
};
export function chooseProjectTheme(projectId: string, next: Theme | null) {
  setProjectThemes((all) => {
    const { [projectId]: _old, ...rest } = all;
    return next ? { ...rest, [projectId]: next } : rest;
  });
  saveLayout();
}
export const [sidebar, setSidebar] = createSignal(true);
/** Width of the side bar in pixels; the user drags it. */
export const SIDEBAR_MIN = 170;
export const SIDEBAR_MAX = 640;
export const [sidebarWidth, setSidebarWidth] = createSignal(240);
export const [messagesOnly, setMessagesOnly] = createSignal(false);
/** Keeps the approval list open even when it is empty. */
export const [approvalsOpen, setApprovalsOpen] = createSignal(false);

/** Ticks once a second, for elapsed times. */
export const [clock, setClock] = createSignal(Date.now());
setInterval(() => !document.hidden && setClock(Date.now()), 1000);
const rest = () => document.documentElement.toggleAttribute("data-resting", !document.hasFocus() || document.hidden);
addEventListener("focus", rest);
addEventListener("blur", rest);
document.addEventListener("visibilitychange", rest);

const derived = createRoot(() => ({
  sessions: createMemo(() => new Map(state.sessions.map((session) => [session.id, session]))),
  projects: createMemo(() => new Map(state.projects.map((project) => [project.id, project]))),
  panes: createMemo(() => tree.leaves(root())),
}));
export const panes = derived.panes;
export const session = (id: string | null | undefined): Session | undefined =>
  id ? derived.sessions().get(id) : undefined;
export const project = (id: string | null | undefined): Project | undefined =>
  id ? derived.projects().get(id) : undefined;

/** The project a pane belongs to: that of its session, or its own. */
export const projectOf = (leaf: tree.Leaf | undefined): Project | undefined =>
  project(session(leaf?.session)?.project ?? leaf?.project);
export const pane = (id: string | null | undefined): tree.Leaf | undefined =>
  derived.panes().find((pane) => pane.id === id);

// ----- calls -----

export function call<T = null>(call: Call): Promise<T> {
  return invoke<T>("host", { call });
}

/** For actions whose only feedback is an error. Returns undefined if it failed. */
export async function attempt<T = null>(request: Call): Promise<T | undefined> {
  try {
    return await call<T>(request);
  } catch (error) {
    toast(String(error), true);
    return undefined;
  }
}

let toastId = 0;
export function toast(text: string, error = false) {
  const id = ++toastId;
  setToasts((list) => [...list.filter((old) => old.text !== text).slice(-3), { id, text, error }]);
  setTimeout(() => setToasts((list) => list.filter((old) => old.id !== id)), error ? 9000 : 4000);
}

// ----- events -----

const listeners: ((next: State) => void)[] = [];
/** Called with every new state before it is applied, so it can be compared with the old one. */
export const onState = (listener: (next: State) => void) => listeners.push(listener);
type Output = Extract<HostEvent, { event: "debugOutput" }>;
const outputs: ((output: Output) => void)[] = [];
export const onOutput = (listener: (output: Output) => void) => outputs.push(listener);
const openers: ((folder: string) => void)[] = [];
export const onOpen = (opener: (folder: string) => void) => openers.push(opener);
const showers: ((session: string) => void)[] = [];
/** Called when the user clicks a notification about a session. */
export const onShow = (show: (session: string) => void) => showers.push(show);

function receive(message: Message) {
  batch(() => {
    switch (message.event) {
      case "connection":
        setConnection(message.problem);
        if (message.problem === null) {
          watch(true);
          reconnected();
          filesReconnected();
          languagesReconnected();
        }
        break;
      case "open":
        openers.forEach((open) => open(message.folder));
        break;
      case "show":
        showers.forEach((show) => show(message.session));
        break;
      case "state":
        if (!loaded()) readLayout(message.state);
        listeners.forEach((listener) => listener(message.state));
        setState(reconcile(message.state));
        setLoaded(true);
        placeProjects();
        watch();
        break;
      case "items":
        receiveItems(message);
        break;
      case "files":
        filesChanged(message);
        break;
      case "found":
        found(message);
        break;
      case "debugOutput":
        outputs.forEach((listener) => listener(message));
        break;
      case "problems":
        problemsChanged(message);
        break;
    }
  });
}

function receiveItems(event: Extract<HostEvent, { event: "items" }>) {
  // Updates that were on their way when the session left the screen.
  if (!watched.includes(event.session)) return;
  if (event.reset || !conversations[event.session]) {
    const fresh = { items: event.items, older: [], earlier: event.earlier };
    setConversations(event.session, fresh);
    return;
  }
  for (const item of event.items) {
    const items = conversations[event.session]?.items ?? [];
    const index = item.seq - (items[0]?.seq ?? item.seq);
    if (index < 0) continue;
    if (items[index]) setConversations(event.session, "items", index, reconcile(item));
    else setConversations(event.session, "items", items.length, item);
  }
  const extra = (conversations[event.session]?.items.length ?? 0) - MAX_ROWS;
  if (extra > 0) setConversations(event.session, "items", (items) => items.slice(extra));
}

export async function loadEarlier(id: string) {
  const before = conversations[id]?.earlier;
  if (before == null) return;
  const page = await attempt<HistoryPage>({ call: "earlier", session: id, before });
  if (!page || conversations[id]?.earlier !== before) return;
  const older = [...page.items, ...(conversations[id]?.older ?? [])];
  setConversations(id, { older, earlier: older.length < MAX_OLDER ? page.earlier : null });
}

let watched: string[] = [];
function watch(again = false) {
  const ids = panes().flatMap((pane) => (pane.session ? [pane.session] : []));
  if (!again && ids.length === watched.length && ids.every((id) => watched.includes(id))) return;
  const gone = watched.filter((id) => !ids.includes(id));
  watched = ids;
  if (gone.length) setConversations(produce((all) => gone.forEach((id) => delete all[id])));
  void attempt({ call: "watch", sessions: ids });
}

// ----- layout -----

function readLayout(from: State) {
  const layout: unknown = from.layout;
  const saved = (typeof layout === "object" && layout ? layout : {}) as Record<string, unknown>;
  arrange(saved, from);
  setQuiet(words(saved.quiet));
  const own = Object.entries(saved.projectThemes ?? {}).filter(
    ([, name]) => typeof name === "string" && THEMES.includes(name as Theme),
  );
  setProjectThemes(Object.fromEntries(own.slice(0, 200)) as Record<string, Theme>);
  const keys = Object.entries(saved.keys ?? {}).filter(([, keys]) => typeof keys === "string");
  setChosenKeys(Object.fromEntries(keys.slice(0, 500)) as Record<string, string>);
  const spaces = Array.isArray(saved.workspaces) ? (saved.workspaces as Partial<Workspace>[]) : [];
  setWorkspaces(
    spaces
      .filter((space) => typeof space?.id === "string" && typeof space.name === "string")
      .slice(0, MAX_WORKSPACES)
      .map((space) => ({ ...space, projects: words(space.projects) }) as Workspace),
  );
  setWorkspaceId(workspaces().find((space) => space.id === saved.workspace)?.id ?? workspaces()[0]?.id ?? null);
  const chosen = THEMES.find((name) => name === saved.theme);
  if (chosen) setTheme(chosen);
  setSidebar(saved.sidebar !== false);
  if (typeof saved.sidebarWidth === "number")
    setSidebarWidth(Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, Math.round(saved.sidebarWidth))));
}

const words = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((word) => typeof word === "string") : [];

/** Puts panes on screen as they were saved, without those whose session or project is gone. */
function arrange(saved: { root?: unknown; focused?: unknown; zoomed?: unknown; left?: unknown }, from: State) {
  let node = tree.read(saved.root);
  for (const leaf of tree.leaves(node)) {
    const gone = leaf.session && !from.sessions.some((session) => session.id === leaf.session);
    const lost = leaf.project && !from.projects.some((project) => project.id === leaf.project);
    if (gone || lost) node = tree.remove(node, leaf.id);
  }
  setRoot(node);
  const ids = tree.leaves(node).map((leaf) => leaf.id);
  const pick = (value: unknown) => ids.find((id) => id === value) ?? null;
  setFocused(pick(saved.focused) ?? ids[0] ?? null);
  setZoomed(pick(saved.zoomed));
  left.clear();
  for (const [id, value] of Object.entries(saved.left ?? {})) {
    const leaf = from.projects.some((project) => project.id === id) && tree.read(value);
    if (leaf && "files" in leaf) left.set(id, leaf);
  }
}

/** What a project's pane showed before it was hidden or used for another project. */
const left = new Map<string, tree.Contents>();
export function leave(leaf: tree.Leaf | undefined) {
  const id = projectOf(leaf)?.id;
  if (leaf && id) left.set(id, leaf);
}
export const leftAt = (id: string | undefined) => (id ? left.get(id) : undefined);

// ----- workspaces: named arrangements, each with its own projects -----

type Arrangement = { root: tree.Node | null; focused: string | null; zoomed: string | null; left: Record<string, tree.Contents> };
/** The arrangement of the one in use is kept in the signals above and is written here on a change. */
type Workspace = { id: string; name: string; projects: string[] } & Partial<Arrangement>;
const MAX_WORKSPACES = 30;
/** Empty until the user makes one. Then there is nothing to choose from. */
export const [workspaces, setWorkspaces] = createSignal<Workspace[]>([]);
const [workspaceId, setWorkspaceId] = createSignal<string | null>(null);
export const workspace = () => workspaces().find((space) => space.id === workspaceId());
/** Projects without notifications. */
export const [quiet, setQuiet] = createSignal<string[]>([]);

const arrangement = (): Arrangement => ({
  root: root(),
  focused: focused(),
  zoomed: zoomed(),
  left: Object.fromEntries([...left].filter(([id]) => project(id))),
});

/** A copy belongs wherever its project does. */
const ownerOf = (id: string) => project(id)?.parent ?? id;
export const isShown = (projectId: string) =>
  !workspace() || workspace()?.projects.includes(ownerOf(projectId));
export const shownProjects = () => state.projects.filter(({ id }) => isShown(id));

const edit = (id: string | undefined, change: (space: Workspace) => Partial<Workspace>) =>
  setWorkspaces((all) => all.map((space) => (space.id === id ? { ...space, ...change(space) } : space)));

/** New projects belong to the workspace in use, and so do those that were in a deleted one. */
function placeProjects() {
  if (!workspaces().length) return;
  const lost = state.projects.filter(
    ({ id, parent }) => !parent && !workspaces().some((space) => space.projects.includes(id)),
  );
  const gone = workspaces().some((space) => space.projects.some((id) => !project(id)));
  if (!lost.length && !gone) return;
  setWorkspaces((all) =>
    all.map((space) => ({ ...space, projects: space.projects.filter((id) => project(id)) })),
  );
  edit(workspace()?.id, ({ projects }) => ({ projects: [...projects, ...lost.map(({ id }) => id)] }));
  saveLayout();
}

export function openWorkspace(id: string) {
  const next = workspaces().find((space) => space.id === id);
  if (!next || next.id === workspaceId()) return;
  batch(() => {
    edit(workspace()?.id, arrangement);
    setWorkspaceId(id);
    arrange(next, state);
    saveLayout();
  });
}

export function newWorkspace(name: string) {
  if (workspaces().length >= MAX_WORKSPACES) return toast(t("tooManyWorkspaces"), true);
  const id = () => crypto.randomUUID().slice(0, 8);
  batch(() => {
    if (!workspaces().length) {
      const projects = state.projects.filter(({ parent }) => !parent).map(({ id }) => id);
      const first = { id: id(), name: t("mainWorkspace"), projects };
      setWorkspaces([first]);
      setWorkspaceId(first.id);
    }
    const space = { id: id(), name, projects: [] };
    setWorkspaces((all) => [...all, space]);
    openWorkspace(space.id);
  });
}

export function renameWorkspace(id: string, name: string) {
  edit(id, () => ({ name }));
  saveLayout();
}

/** Its sessions go on, and its projects move to another workspace unless they are in one. */
export function deleteWorkspace(id: string) {
  batch(() => {
    const other = workspaces().find((space) => space.id !== id);
    if (id === workspaceId() && other) openWorkspace(other.id);
    const rest = workspaces().filter((space) => space.id !== id);
    // With only one left there is nothing to choose, and it shows everything again.
    setWorkspaces(rest.length > 1 ? rest : []);
    if (rest.length <= 1) setWorkspaceId(null);
    placeProjects();
    saveLayout();
  });
}

/** Shows a project in a workspace, or no longer. It is always in one at least. */
export function putInWorkspace(projectId: string, spaceId: string, on: boolean) {
  const own = ownerOf(projectId);
  if (!on && workspaces().filter((space) => space.projects.includes(own)).length < 2) {
    return toast(t("lastWorkspace"), true);
  }
  edit(spaceId, ({ projects }) => {
    const rest = projects.filter((id) => id !== own);
    return { projects: on ? [...rest, own] : rest };
  });
  if (!on && spaceId === workspaceId()) {
    for (const leaf of panes()) {
      if (ownerOf(projectOf(leaf)?.id ?? "") === own) setRoot(tree.remove(root(), leaf.id));
    }
    if (!pane(focused())) setFocused(panes()[0]?.id ?? null);
  }
  saveLayout();
}

/** Goes to a workspace that shows this project. */
export function visitProject(projectId: string | undefined) {
  if (!projectId || isShown(projectId)) return;
  const own = ownerOf(projectId);
  const space = workspaces().find((space) => space.projects.includes(own));
  if (space) openWorkspace(space.id);
}

export function setNotifications(projectId: string, on: boolean) {
  setQuiet((all) => (on ? all.filter((id) => id !== projectId) : [...all, projectId]));
  saveLayout();
}

let saving: ReturnType<typeof setTimeout> | undefined;
/** Saves the arrangement and preferences shortly after the last change. */
export function saveLayout() {
  watch();
  if (!loaded()) return;
  clearTimeout(saving);
  saving = setTimeout(() => {
    const layout = {
      ...arrangement(),
      theme: theme(),
      sidebar: sidebar(),
      sidebarWidth: sidebarWidth(),
      workspaces: workspaces(),
      workspace: workspaceId(),
      quiet: quiet().filter((id) => project(id)),
      projectThemes: Object.fromEntries(Object.entries(projectThemes()).filter(([id]) => project(id))),
      keys: chosenKeys(),
    };
    void attempt({ call: "saveLayout", layout });
  }, 400);
}

// ----- sessions with news -----

const [reads, setReads] = createStore<Record<string, number>>(
  (() => {
    try {
      return JSON.parse(localStorage.getItem("read") ?? "{}") as Record<string, number>;
    } catch {
      return {};
    }
  })(),
);

/** The count starts again when the host restarts, so any difference means news. */
export const unread = (session: Session) =>
  ["idle", "asleep", "crashed"].includes(session.phase) &&
  session.turns > 0 &&
  session.turns !== reads[session.id];

export function markRead(session: Session) {
  if (reads[session.id] === session.turns) return;
  setReads(session.id, session.turns);
  const known = Object.entries(reads).filter(([id]) => state.sessions.some((s) => s.id === id));
  localStorage.setItem("read", JSON.stringify(Object.fromEntries(known)));
}

export const sessionTitle = (session: Session | undefined) => session?.title || t("untitled");

export function connect() {
  const channel = new Channel<Message>();
  channel.onmessage = receive;
  const terminals = new Channel<ArrayBuffer | number[]>();
  terminals.onmessage = draw;
  void invoke("attach", { channel, terminals });
  followFiles();
}
