// What the window knows about the files of projects. The editor itself is in Editor.tsx.
import { createEffect, createMemo, createRoot, createSignal } from "solid-js";
import { createStore, produce } from "solid-js/store";

import { addToMessage, change, focusTool, paneOf, sessionFor, split } from "./actions";
import type { FoundFile } from "./generated/FoundFile";
import type { HostEvent } from "./generated/HostEvent";
import type { Listing } from "./generated/Listing";
import * as tree from "./layout";
import {
  attempt,
  call,
  focused,
  pane,
  panes,
  project,
  projectOf,
  sidebar,
  state,
  toast,
} from "./store";
import { t } from "./text";

/** A file or folder of a project. The path is relative and uses `/`. */
export type Place = { project: string; path: string };
/** Windows does not tell capital letters apart. */
export const keyOf = (place: Place) => `${place.project}|${place.path.toLowerCase()}`;
export const nameOf = (path: string) => path.split("/").at(-1) ?? path;
export const folderOf = (path: string) => path.split("/").slice(0, -1).join("/");
export const join = (folder: string, name: string) => (folder ? `${folder}/${name}` : name);
/** Files that a language server pointed to can be outside of the project. */
export const isOutside = (path: string) => /^([a-z]:)?\//i.test(path);
export const fullPath = (place: Place) =>
  (isOutside(place.path) ? "" : `${project(place.project)?.folder ?? ""}\\`) +
  place.path.replaceAll("/", "\\");

export type View = "projects" | "files" | "search" | "git" | "problems" | "debug";
/** Small choices that stay on this PC. */
export function remembered<T extends string>(name: string, usual: T) {
  const [value, setValue] = createSignal<T>((localStorage.getItem(name) as T | null) ?? usual);
  const set = (next: T) => {
    localStorage.setItem(name, next);
    setValue(() => next);
  };
  return [value, set] as const;
}
export const [view, setView] = remembered<View>("view", "projects");
export const [wrap, setWrap] = remembered<"on" | "off">("wrap", "off");
export const [minimap, setMinimap] = remembered<"on" | "off">("minimap", "off");

/** The project that the file tree shows: that of the focused pane, or the last one that had it. */
const [lastProject, setLastProject] = createSignal<string>();
export const treeProject = () => project(lastProject()) ?? state.projects[0];
export const showTreeOf = setLastProject;

/** Files with changes that are not saved. The editor keeps this up to date. */
export const [unsaved, setUnsaved] = createStore<Record<string, true | undefined>>({});

// ----- the tree -----

export type Row = { path: string; name: string; folder: boolean; depth: number };

// Plain maps with one signal, because a folder can have tens of thousands of entries.
const listings = new Map<string, Listing>();
const expanded = new Set<string>();
const [version, setVersion] = createSignal(0);
const bump = () => setVersion(version() + 1);

const loading = new Map<string, Promise<void>>();
/** Reads a folder. Calls that come while it is read get the same answer. */
function load(place: Place): Promise<void> {
  const key = keyOf(place);
  const running = loading.get(key);
  if (running) return running;
  const run = call<Listing>({ call: "listFolder", project: place.project, folder: place.path })
    .then((listing) => void listings.set(key, listing))
    .catch(() => {
      // The folder is gone. Its parent will show that.
      listings.delete(key);
      expanded.delete(key);
    })
    .finally(() => {
      loading.delete(key);
      bump();
    });
  loading.set(key, run);
  return run;
}

export const isExpanded = (place: Place) => (version(), expanded.has(keyOf(place)));

export async function expand(place: Place, open = !expanded.has(keyOf(place))) {
  const key = keyOf(place);
  if (open) expanded.add(key);
  else expanded.delete(key);
  if (open && !listings.has(key)) await load(place);
  bump();
}

/** Every visible row of a project's tree, in order. */
export function rowsOf(id: string): Row[] {
  version();
  const rows: Row[] = [];
  const add = (folder: string, depth: number) => {
    const listing = listings.get(keyOf({ project: id, path: folder }));
    for (const entry of listing?.entries ?? []) {
      const path = join(folder, entry.name);
      rows.push({ path, name: entry.name, folder: entry.folder, depth });
      if (entry.folder && expanded.has(keyOf({ project: id, path }))) add(path, depth + 1);
    }
  };
  add("", 0);
  return rows;
}

export const collapseAll = () => {
  expanded.clear();
  bump();
};
export const isLoaded = (id: string) => (version(), listings.has(keyOf({ project: id, path: "" })));
export const loadRoot = (id: string) => load({ project: id, path: "" });

/** Opens all folders above a file, so that its row exists. */
export async function unfold(place: Place) {
  const parts = folderOf(place.path).split("/").filter(Boolean);
  for (let count = 1; count <= parts.length; count++) {
    await expand({ project: place.project, path: parts.slice(0, count).join("/") }, true);
  }
}

// ----- changes on disk -----

type Change = { project: string; paths: string[]; all: boolean };
const followers: ((change: Change) => void)[] = [];
/** The editor listens here for changes of open files. */
export function onFiles(follower: (change: Change) => void): () => void {
  followers.push(follower);
  return () => void followers.splice(followers.indexOf(follower), 1);
}

export function filesChanged({ project, paths, all }: Change) {
  const known = [...listings.keys()].filter((key) => key.startsWith(`${project}|`));
  const touched = new Set(paths.map((path) => keyOf({ project, path: folderOf(path) })));
  for (const key of known) {
    if (all || touched.has(key)) void load({ project, path: key.slice(project.length + 1) });
  }
  followers.forEach((follow) => follow({ project, paths, all }));
}

/** Reads everything on screen again. */
export function refreshFiles() {
  state.projects.forEach((project) => filesChanged({ project: project.id, paths: [], all: true }));
}

let watching = "";
/** Follows the projects whose files are on screen. Called once by the window. */
export function followFiles() {
  createRoot(() => {
    createEffect(() => {
      const id = projectOf(pane(focused()))?.id;
      if (id) setLastProject(id);
    });
    const wanted = createMemo(() => {
      const ids = panes().flatMap((leaf) => {
        const visible = leaf.tools.includes("code") || leaf.tools.includes("tree");
        const id = visible && projectOf(leaf)?.id;
        return id ? [id] : [];
      });
      // The focused project's branch is in the status bar.
      const front = projectOf(pane(focused()))?.id;
      const shown = sidebar() && view() !== "projects" ? treeProject()?.id : undefined;
      return [...new Set([...ids, front, shown].filter((id) => id !== undefined))].sort();
    });
    createEffect(() => watchFiles(wanted()));
  });
}

function watchFiles(projects: string[]) {
  const key = projects.join();
  if (key === watching) return;
  const before = watching.split(",");
  watching = key;
  void attempt({ call: "watchFiles", projects });
  // Nobody was watching these, so anything may have happened.
  for (const project of projects) {
    if (!before.includes(project)) filesChanged({ project, paths: [], all: true });
  }
}

/** The connection to the host is new, and with it nothing is watched any more. */
export function filesReconnected() {
  const projects = watching.split(",").filter(Boolean);
  watching = "";
  if (projects.length) watchFiles(projects);
}

// ----- opening -----

export type Jump = { key: string; pane: string; line: number; column: number; length: number; near?: boolean };
/** Markdown files that are shown as text with headings and lists. */
const [formatted, setFormatted] = createSignal<ReadonlySet<string>>(new Set());
export const isFormatted = (place: Place) => formatted().has(keyOf(place));
export const isMarkdown = (path: string) => /\.(md|markdown|mdx)$/i.test(path);
export function toggleFormatted(place: Place) {
  const next = new Set(formatted());
  if (!next.delete(keyOf(place))) next.add(keyOf(place));
  setFormatted(next);
}

/** Where the editor should go once the file is there. */
export const [jump, setJump] = createSignal<Jump | null>(null);
/** The pane whose editor takes the focus as soon as it is there. */
export const [wantsFocus, setWantsFocus] = createSignal<string | null>(null);

type How = {
  line?: number;
  column?: number;
  length?: number;
  /** Keep the tab. Otherwise the next file opened this way replaces it. */
  keep?: boolean;
  beside?: boolean;
  pane?: string;
  /** Scroll only if the line is not on screen. */
  near?: boolean;
  /** Go to the editor. */
  focus?: boolean;
  /** Leave the focus where it is. */
  quiet?: boolean;
};

/** Opens a file in a pane of its project. */
export function openFile(place: Place, how: How = {}) {
  const same = (file: string) => file.toLowerCase() === place.path.toLowerCase();
  const fits = panes().filter((leaf) => projectOf(leaf)?.id === place.project);
  const shows = (leaf: tree.Leaf) => leaf.files.some(same) && leaf.tools.includes("code");
  let leaf =
    fits.find((leaf) => leaf.id === how.pane) ??
    fits.find((leaf) => leaf.id === focused()) ??
    fits.find(shows) ??
    fits.find((leaf) => leaf.tools.includes("code")) ??
    fits[0];
  let id = leaf?.id;
  if (!leaf || how.beside) {
    const { path } = place;
    const only: Partial<tree.Contents> = {
      tools: ["code"],
      hidden: ["tree", "chat", "terminal"],
      files: [path],
      file: path,
      preview: how.keep ? null : path,
    };
    const edge = how.beside ? "right" : undefined;
    id = split({ ...(leaf ? only : { ...only, hidden: ["terminal"] }), project: place.project }, edge, id);
    leaf = pane(id);
  }
  if (!leaf || !id) return;
  const path = leaf.files.find(same) ?? place.path;
  let files = leaf.files;
  let preview = leaf.preview;
  if (!files.includes(path)) {
    const key = preview && keyOf({ ...place, path: preview });
    // Takes the place of the last file that was only looked at.
    const replaced = key && !unsaved[key] ? files.indexOf(preview ?? "") : -1;
    files = replaced >= 0 ? files.with(replaced, path) : [...files, path];
    preview = how.keep ? (replaced >= 0 ? null : preview) : path;
    if (files.length > tree.MAX_FILES) return toast(t("tooManyTabs"), true);
  } else if (how.keep && preview === path) preview = null;
  // Chat stays visible beside the file if there is room for both.
  const wide = document.querySelector(`[data-pane="${id}"]`)?.clientWidth ?? 0;
  const tools = tree.TOOLS.filter(
    (tool) =>
      tool === "code" ||
      (leaf.tools.includes(tool) && (tool === "terminal" || (tool === "tree" ? wide >= 560 : wide >= 900))),
  );
  change(id, { files, file: path, preview, ...(leaf.tools.includes("code") ? {} : { tools }) });
  if (how.line !== undefined) {
    const { line, column = 0, length = 0, near } = how;
    setJump({ key: keyOf({ ...place, path }), pane: id, line, column, length, near });
  }
  if (how.quiet) return;
  if (how.keep || how.focus || how.line !== undefined) {
    setWantsFocus(id);
    focusTool(id, "code");
  }
}

const PLACE = /^(.*?)(?:#L(\d+)(?:-L?\d+)?|:(\d+)(?::(\d+))?|\((\d+)(?:,\s*(\d+))?\))?$/;
/** Takes `src/a.ts:12:5`, `a.ts(12,5)` and `a.ts#L12` apart. */
export function readPlace(text: string): { path: string; line?: number; column?: number } {
  const [, path = text, a, b, columnB, c, columnC] = PLACE.exec(text) ?? [];
  const line = Number(a ?? b ?? c);
  const column = Number(columnB ?? columnC ?? 1) - 1;
  return line ? { path, line, column } : { path };
}

/** Which of some texts name files of a project: the text with the file's path. */
export async function knownPaths(id: string, texts: string[]): Promise<Map<string, string>> {
  const paths = texts.map((text) => readPlace(text).path);
  const found = await call<(string | null)[]>({ call: "checkPaths", project: id, paths }).catch(
    () => [],
  );
  return new Map(texts.flatMap((text, at) => (found[at] ? [[text, found[at]]] : [])));
}

/** Opens what a text such as `src/a.ts:12` names, if it is a file of the project. */
export async function openNamed(id: string | undefined, text: string) {
  const path = id && (await knownPaths(id, [text])).get(text);
  if (!id || !path) return toast(t("notInProject"));
  const { line, column } = readPlace(text);
  openFile({ project: id, path }, { line, column, focus: true });
}

/** Adds a file to the message of a session of its project: `@src/a.ts#L3-9 `. */
export function mention({ project, path }: Place, lines = "") {
  const leaf = pane(focused());
  const session = sessionFor(projectOf(leaf)?.id === project ? leaf : paneOf(project));
  const name = /\s/.test(path) ? `"${path}"` : path;
  if (session) addToMessage(session, `@${name}${lines} `);
}

/** A file or folder has a new name, or is gone if `to` is null. */
export function renamed(place: Place, to: string | null) {
  const from = place.path.toLowerCase();
  const next = (file: string): string | null => {
    const path = file.toLowerCase();
    if (path !== from && !path.startsWith(`${from}/`)) return file;
    return to === null ? null : to + file.slice(from.length);
  };
  for (const leaf of panes()) {
    if (projectOf(leaf)?.id !== place.project) continue;
    const files = leaf.files.map(next).filter((file) => file !== null);
    if (files.join("|") === leaf.files.join("|")) continue;
    const file = (leaf.file && next(leaf.file)) ?? files.at(-1) ?? null;
    change(leaf.id, { files, file, preview: leaf.preview && next(leaf.preview) });
  }
}

// ----- searching -----

export type Results = { project: string; files: FoundFile[] };
export const [results, setResults] = createStore<{
  id: number;
  running: boolean;
  complete: boolean;
  lines: number;
  list: Results[];
}>({ id: 0, running: false, complete: true, lines: 0, list: [] });

export type Wanted = { text: string; case: boolean; word: boolean; regex: boolean };

/** Returns what is wrong with the search text, if something is. */
export async function startSearch(projects: string[], wanted: Wanted): Promise<string | null> {
  const id = results.id + 1;
  setResults({ id, running: wanted.text !== "", complete: true, lines: 0, list: [] });
  try {
    await call({ call: "search", search: id, projects, ...wanted });
    return null;
  } catch (error) {
    if (results.id === id) setResults("running", false);
    return String(error);
  }
}

export function found(event: Extract<HostEvent, { event: "found" }>) {
  if (event.search !== results.id) return;
  setResults(
    produce((all) => {
      if (event.complete !== null) {
        all.running = false;
        all.complete = event.complete;
      }
      if (!event.files.length) return;
      let of = all.list.find((one) => one.project === event.project);
      if (!of) all.list.push((of = { project: event.project, files: [] }));
      for (const file of event.files) all.lines += file.lines.length;
      (all.list.find((one) => one.project === event.project) ?? of).files.push(...event.files);
    }),
  );
}
