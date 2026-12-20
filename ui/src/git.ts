// What the window knows about the repositories of projects.
import { createEffect, createMemo, createRoot, createSignal, on } from "solid-js";
import { createStore, reconcile } from "solid-js/store";

import { addToMessage, paneOf, sessionFor } from "./actions";
import {
  type Place,
  folderOf,
  keyOf,
  nameOf,
  onFiles,
  openFile,
  remembered,
  treeProject,
  unsaved,
  view,
} from "./files";
import type { FileText } from "./generated/FileText";
import type { GitAct } from "./generated/GitAct";
import type { GitCompare } from "./generated/GitCompare";
import type { GitFile } from "./generated/GitFile";
import type { GitStatus } from "./generated/GitStatus";
import { call, focused, pane, panes, project, projectOf, setDialog, sidebar, state, toast } from "./store";
import { type Key, t } from "./text";

/** `status` is undefined until it is known and null if there is no repository. */
type Known = { status?: GitStatus | null; problem?: string | null; busy?: number };
const [gits, setGits] = createStore<Record<string, Known | undefined>>({});
export const gitOf = (id: string | undefined) => (id ? gits[id] : undefined);
/** Goes up with every look at a repository. Comparisons read their files again then. */
const [looks, setLooks] = createStore<Record<string, number | undefined>>({});
export const looksOf = (id: string) => looks[id] ?? 0;

// ----- keeping it up to date -----

/** Reading one repository never overlaps, and leaves pauses so that a busy build stays fast. */
type Reader = { running: boolean; again: "no" | "soon" | "now"; next: number; timer?: ReturnType<typeof setTimeout> };
const readers = new Map<string, Reader>();

function ask(id: string, now = false) {
  if (!project(id)?.trusted) return;
  let reader = readers.get(id);
  if (!reader) readers.set(id, (reader = { running: false, again: "no", next: 0 }));
  if (reader.running) {
    if (reader.again !== "now") reader.again = now ? "now" : "soon";
    return;
  }
  clearTimeout(reader.timer);
  const wait = now ? 0 : Math.max(0, reader.next - Date.now());
  reader.timer = setTimeout(() => void look(id, reader), wait);
}

async function look(id: string, reader: Reader) {
  reader.running = true;
  const began = Date.now();
  try {
    const status = await call<GitStatus | null>({ call: "gitStatus", project: id });
    const known = { ...gits[id], status, problem: null };
    setGits(id, reconcile(known, { key: "path", merge: true }));
  } catch (error) {
    setGits(id, { ...gits[id], problem: String(error) });
  }
  setLooks(id, looksOf(id) + 1);
  reader.running = false;
  reader.next = Date.now() + Math.max(1000, 5 * (Date.now() - began));
  const { again } = reader;
  reader.again = "no";
  if (again !== "no") ask(id, again === "now");
}

export const refreshGit = (id: string) => ask(id, true);

/** Projects whose state is out of date, but not on screen. */
const stale = new Set<string>();

createRoot(() => {
  const shown = createMemo(() => {
    const ids = new Set<string | undefined>([projectOf(pane(focused()))?.id]);
    if (sidebar() && view() !== "projects") ids.add(treeProject()?.id);
    for (const leaf of panes()) if (readDiff(leaf.file)) ids.add(projectOf(leaf)?.id);
    return [...ids].filter((id) => id !== undefined && !!project(id)?.trusted).sort() as string[];
  });
  createEffect(
    on(
      () => shown().join(),
      () => {
        for (const id of shown()) if (stale.delete(id) || !gits[id]) ask(id, true);
      },
    ),
  );
  onFiles(({ project }) => (shown().includes(project) ? ask(project) : stale.add(project)));
  const all = () => {
    state.projects.forEach(({ id }) => stale.add(id));
    for (const id of shown()) if (stale.delete(id)) ask(id);
  };
  addEventListener("focus", all);
  // A repository above the project's folder is not watched.
  setInterval(() => {
    if (document.hasFocus()) for (const id of shown()) if (gits[id]?.status?.inside) ask(id);
  }, 10_000);
});

/** Does something and shows the result. Returns undefined if it failed. */
export async function doGit(id: string, act: GitAct): Promise<string | null | undefined> {
  const busy = (by: number) => setGits(id, (known) => ({ ...known, busy: (known?.busy ?? 0) + by }));
  busy(1);
  const done = await call<string | null>({ call: "git", project: id, act }).catch((error) => {
    // The list and the editor show what to do about conflicts. Git's long text adds nothing.
    const text = String(error);
    if (/^CONFLICT /m.test(text)) toast(t("conflictsNow"));
    else toast(text, true);
    return undefined;
  });
  busy(-1);
  // A merge that stopped at a conflict failed, but changed files too.
  ask(id, true);
  return done;
}

// ----- paths -----

/** The path inside the project, or undefined for a file elsewhere in the repository. */
export function ownPath(status: GitStatus, path: string): string | undefined {
  return path.startsWith(status.inside) ? path.slice(status.inside.length) : undefined;
}

export type Mark = { kind: "new" | "changed" | "conflict"; letter: string };
/** Colours of files and folders in the tree, by `keyOf`. */
export function marksOf(id: string): Map<string, Mark> {
  const all = new Map<string, Mark>();
  const status = gits[id]?.status;
  if (!status) return all;
  for (const file of status.files) {
    const path = ownPath(status, file.path);
    if (!path) continue;
    const mark = markOf(file);
    all.set(keyOf({ project: id, path }), mark);
    for (let folder = folderOf(path); folder; folder = folderOf(folder)) {
      const key = keyOf({ project: id, path: folder });
      const before = all.get(key);
      if (before?.kind === "conflict" || before?.kind === mark.kind) continue;
      const kind = mark.kind === "conflict" ? "conflict" : before ? "changed" : mark.kind;
      all.set(key, { kind, letter: "" });
    }
  }
  return all;
}

export function markOf(file: GitFile): Mark {
  if (file.conflict) return { kind: "conflict", letter: "!" };
  const letter = file.changed ?? file.staged ?? "";
  return { kind: "UA".includes(letter) ? "new" : "changed", letter };
}

export const conflictIn = (place: Place) => {
  const status = gits[place.project]?.status;
  const path = status && status.inside + place.path;
  return !!status?.files.some((file) => file.conflict && file.path === path);
};

// ----- comparisons, which are tabs like files -----

export type Diff = { path: string; from: string | null; compare: GitCompare };

/** The name of the tab. File names on Windows cannot contain `:` or `?`. */
export function diffTab({ path, from, compare }: Diff): string {
  const of = compare.of === "commit" ? compare.id : compare.of;
  return `diff:${of}:${path}${from ? `?${from}` : ""}`;
}

export function readDiff(tab: string | null | undefined): Diff | undefined {
  const [, of, path, from] = /^diff:(\w+):([^?]+)(?:\?(.+))?$/.exec(tab ?? "") ?? [];
  if (!of || !path) return undefined;
  const compare: GitCompare = of === "work" || of === "staged" ? { of } : { of: "commit", id: of };
  return { path, from: from ?? null, compare };
}

export function diffTitle({ path, compare }: Diff): string {
  const kind =
    compare.of === "work" ? t("notStaged") : compare.of === "staged" ? t("staged") : compare.id.slice(0, 7);
  return `${nameOf(path)} (${kind})`;
}

export const openDiff = (id: string, diff: Diff, how: { keep?: boolean; beside?: boolean } = {}) =>
  openFile({ project: id, path: diffTab(diff) }, how);

export const [sideBySide, setSideBySide] = remembered<"on" | "off">("sideBySide", "off");

// ----- things that are offered in several places -----

export function discard(id: string, files: GitFile[]) {
  const [only] = files;
  if (!only) return;
  setDialog({
    kind: "confirm",
    title:
      files.length === 1
        ? t("discardAsk", { name: nameOf(only.path) })
        : t("discardManyAsk", { n: files.length }),
    note: t("discardNote"),
    action: t("discard"),
    run: () => void doGit(id, { git: "discard", paths: files.map((file) => file.path) }),
  });
}

/** Puts a request about conflicts into the message box. The user sends it. */
export function askAboutConflicts(id: string, paths: string[]) {
  const to = sessionFor(paneOf(id));
  const names = paths.map((path) => `@${/\s/.test(path) ? `"${path}"` : path}`).join(" ");
  if (to) addToMessage(to, `${t("conflictPrompt")} ${names} `);
}

/** Stages files whose conflicts are solved. Asks first if there are still marks in them. */
export async function markSolved(id: string, paths: string[]) {
  const status = gits[id]?.status;
  if (!status) return;
  const run = () => void doGit(id, { git: "stage", paths });
  for (const path of paths) {
    const own = ownPath(status, path);
    if (own === undefined) continue;
    if (unsaved[keyOf({ project: id, path: own })]) return toast(t("saveFirst"), true);
    // A file that one side deleted is not there.
    const file = await call<FileText>({ call: "readFile", project: id, path: own }).catch(() => null);
    if (!file || !/^<{7} /m.test(file.text)) continue;
    const title = t("marksLeft", { name: nameOf(path) });
    return setDialog({ kind: "confirm", title, note: t("marksLeftNote"), action: t("markSolved"), run });
  }
  run();
}

export const doingText = (status: GitStatus): Key | undefined =>
  status.doing
    ? ({ merge: "doingMerge", rebase: "doingRebase", cherryPick: "doingCherryPick", revert: "doingRevert" } as const)[
        status.doing
      ]
    : undefined;

/** The history shown in the sidebar is that of this file only. */
export const [historyOf, setHistoryOf] = createSignal<Place | null>(null);
