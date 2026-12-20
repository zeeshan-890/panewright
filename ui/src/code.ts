// What language servers found, and which server a file has. The editor's side is in smart.ts.
import { createMemo, createRoot } from "solid-js";
import { createStore, produce, reconcile } from "solid-js/store";

import { addToMessage, paneOf, sessionFor } from "./actions";
import { type Place, isOutside, keyOf, openFile } from "./files";
import type { CodePlace } from "./generated/CodePlace";
import type { HostEvent } from "./generated/HostEvent";
import type { LanguageServer } from "./generated/LanguageServer";
import type { Problem } from "./generated/Problem";
import { attempt, project, setDialog, state } from "./store";
import { t } from "./text";

// The same endings as in kk-lsp.
const ENDINGS: Record<string, string> = {
  rust: "rs",
  typescript: "ts mts cts tsx js mjs cjs jsx",
  python: "py pyi",
  go: "go",
  c: "c h cc cpp cxx hpp hh",
  json: "json jsonc",
  css: "css scss less",
  html: "html htm",
};
const languages = new Map(
  Object.entries(ENDINGS).flatMap(([name, endings]) => endings.split(" ").map((one) => [one, name])),
);
export const NAMES: Record<string, string> = {
  rust: "Rust",
  typescript: "TypeScript",
  python: "Python",
  go: "Go",
  c: "C/C++",
  json: "JSON",
  css: "CSS",
  html: "HTML",
};
export const serverLanguage = (path: string) => languages.get(path.split(".").at(-1)?.toLowerCase() ?? "");

/** Whether a language server can help with a file at all. */
export const isSmart = (place: Place) =>
  !!serverLanguage(place.path) && !isOutside(place.path) && !!project(place.project)?.trusted;

export function serverOf(place: Place): LanguageServer | undefined {
  const language = serverLanguage(place.path);
  return state.languages.find((one) => one.project === place.project && one.language === language);
}

// ----- problems -----

export type FileProblems = { project: string; path: string; problems: Problem[] };
const [problems, setProblems] = createStore<Record<string, FileProblems>>({});
export const problemsOf = (place: Place): Problem[] => problems[keyOf(place)]?.problems ?? [];

export function problemsChanged({ project, path, problems: list }: Extract<HostEvent, { event: "problems" }>) {
  const key = keyOf({ project, path });
  if (list.length) setProblems(key, { project, path, problems: list });
  else setProblems(produce((all) => void delete all[key]));
}

const followers: (() => void)[] = [];
/** The editor listens here for a new host, which does not know the open files yet. */
export const onNewHost = (follower: () => void) => followers.push(follower);
export function languagesReconnected() {
  setProblems(reconcile({}));
  followers.forEach((follow) => follow());
}

/** Switches the language servers of a project. Its open files are told to them again. */
export async function setLanguages(id: string, on: boolean) {
  const done = await attempt({ call: "setLanguages", project: id, on });
  if (done !== undefined && on) followers.forEach((follow) => follow());
}

const counts = createRoot(() =>
  createMemo(() => {
    const all = new Map<string, { errors: number; warnings: number }>();
    for (const { project, problems: list } of Object.values(problems)) {
      const of = all.get(project) ?? { errors: 0, warnings: 0 };
      for (const { severity } of list) {
        if (severity === "error") of.errors++;
        if (severity === "warning") of.warnings++;
      }
      all.set(project, of);
    }
    return all;
  }),
);
export const problemCount = (id: string | undefined) => counts().get(id ?? "");

/** The files of a project with errors or warnings, worst first. Hints are only in the editor. */
export function problemFiles(id: string): FileProblems[] {
  const worst = (file: FileProblems) => (file.problems.some((one) => one.severity === "error") ? 0 : 1);
  return Object.values(problems)
    .filter((file) => file.project === id)
    .map((file) => ({
      ...file,
      problems: file.problems
        .filter((one) => one.severity !== "hint")
        .toSorted((a, b) => a.span.from.line - b.span.from.line),
    }))
    .filter((file) => file.problems.length)
    .sort((a, b) => worst(a) - worst(b) || a.path.localeCompare(b.path));
}

/** Puts a request to fix problems into the message of a session of the project. */
export function fixWithClaude({ project: id, path }: Place, list: Problem[]) {
  const session = sessionFor(paneOf(id));
  if (!session || !list.length) return;
  const name = /\s/.test(path) ? `"${path}"` : path;
  const lines = list.slice(0, 20).map(({ span, text, source }) => {
    const { line, column } = span.from;
    return `- ${path}:${line + 1}:${column + 1} ${text.replaceAll("\n", "\n  ")}${source ? ` (${source})` : ""}`;
  });
  addToMessage(session, `${t("fixPrompt")} @${name}\n${lines.join("\n")}\n`);
}

// ----- moving around -----

export type Stop = Place & { line: number; column: number };
const MAX_STOPS = 50;
let stops: Stop[] = [];
let at = 0;
const same = (a: Stop | undefined, b: Stop) => !!a && keyOf(a) === keyOf(b) && a.line === b.line;

/** Goes to a place in a file. `from` is where the user comes back to with Alt+Left. */
export function goTo(to: Stop, from?: Stop, how: { length?: number; beside?: boolean } = {}) {
  if (from) {
    stops = [...stops.slice(0, at).filter((stop) => !same(stop, from)), from, to].slice(-MAX_STOPS);
    at = stops.length - 1;
  }
  openFile(to, { line: to.line, column: to.column, focus: true, ...how });
}

/** Alt+Left and Alt+Right. Returns false if there is nowhere to go. */
export function travel(step: -1 | 1, here: Stop): boolean {
  const next = stops[at + step];
  if (!next) return false;
  stops[at] = here;
  at += step;
  goTo(next);
  return true;
}

export function showPlaces(title: string, project: string, places: CodePlace[], from: Stop) {
  setDialog({ kind: "places", title, project, places, from });
}
