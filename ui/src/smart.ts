// The editor's side of language servers: suggestions, explanations, problems, jumps and changes.
import {
  type Completion,
  type CompletionContext,
  type CompletionResult,
  autocompletion,
  completeAnyWord,
  snippet,
} from "@codemirror/autocomplete";
import { indentUnit } from "@codemirror/language";
import { type Diagnostic, setDiagnostics } from "@codemirror/lint";
import { EditorState, type Extension, Prec, StateEffect, StateField, type Text } from "@codemirror/state";
import {
  Decoration,
  type DecorationSet,
  EditorView,
  type Tooltip,
  ViewPlugin,
  type ViewUpdate,
  hoverTooltip,
  keymap,
  showTooltip,
} from "@codemirror/view";
import { createComponent } from "solid-js";
import { render } from "solid-js/web";

import { Markdown } from "./Markdown";
import { keysOf } from "./keys";
import { editorKeys } from "./editorKeys";
import { type Buffer, openBuffer } from "./buffers";
import { type Stop, fixWithClaude, goTo, problemsOf, serverLanguage, serverOf, showPlaces, travel } from "./code";
import { isPaused } from "./debug";
import { type Place, isOutside } from "./files";
import type { CallHelp } from "./generated/CallHelp";
import type { CodeAsk } from "./generated/CodeAsk";
import type { CodeEdit } from "./generated/CodeEdit";
import type { CodePlace } from "./generated/CodePlace";
import type { FileEdits } from "./generated/FileEdits";
import type { FileText } from "./generated/FileText";
import type { Fixes } from "./generated/Fixes";
import type { Problem } from "./generated/Problem";
import type { Spot } from "./generated/Spot";
import type { Suggestion } from "./generated/Suggestion";
import type { SuggestionMore } from "./generated/SuggestionMore";
import type { Suggestions } from "./generated/Suggestions";
import { type MenuItem, openMenu } from "./parts";
import { call, setDialog, toast } from "./store";
import { t } from "./text";

// ----- places -----

export function offsetOf(doc: Text, { line, column }: Spot): number {
  if (line >= doc.lines) return doc.length;
  const at = doc.line(line + 1);
  return Math.min(at.to, at.from + column);
}
export function spotOf(doc: Text, offset: number): Spot {
  const line = doc.lineAt(offset);
  return { line: line.number - 1, column: offset - line.from };
}
const stopAt = (place: Place, view: EditorView): Stop => {
  const { line, column } = spotOf(view.state.doc, view.state.selection.main.head);
  return { ...place, line: line + 1, column };
};

/** Asks the server of a file, which first gets the newest text. */
async function ask<T>(buffer: Buffer, ask: CodeAsk): Promise<T | null> {
  await buffer.tellServer();
  return call<T | null>({ call: "code", ...buffer.place, ask });
}
const quietly = <T>(buffer: Buffer, what: CodeAsk) => ask<T>(buffer, what).catch(() => null);

async function loudly<T>(buffer: Buffer, what: CodeAsk): Promise<T | null> {
  try {
    return await ask<T>(buffer, what);
  } catch (error) {
    toast(String(error), true);
    return null;
  }
}

/** Markdown in a part of the editor. */
function prose(text: string): { dom: HTMLElement; destroy: () => void } {
  const dom = document.createElement("div");
  dom.className = "code-note";
  const destroy = render(() => createComponent(Markdown, { text }), dom);
  return { dom, destroy };
}

// ----- suggestions -----

/** Turns `foo(${1:x})$0` into the way CodeMirror writes it. */
export function template(text: string): string {
  let at = 0;
  const read = (inside: boolean): string => {
    let out = "";
    while (at < text.length) {
      const char = text[at++]!;
      if (char === "\\" && /[$}\\]/.test(text[at] ?? "")) out += plainly(text[at++]!);
      else if (char === "}" && inside) return out;
      else if (char !== "$") out += plainly(char);
      else {
        const rest = text.slice(at);
        const simple = /^\d+/.exec(rest)?.[0];
        const open = /^\{(\d+)(:|\||\})/.exec(rest);
        if (simple) {
          at += simple.length;
          out += field(simple, "");
        } else if (open) {
          at += open[0].length;
          if (open[2] === "}") out += field(open[1]!, "");
          else if (open[2] === "|") {
            const end = text.indexOf("|}", at);
            const first = text.slice(at, end < 0 ? undefined : end).split(",")[0] ?? "";
            at = end < 0 ? text.length : end + 2;
            out += field(open[1]!, first);
          } else {
            const inner = read(true);
            // CodeMirror has no places inside of places. The inner ones are the useful ones.
            out += /\$\{/.test(inner) ? inner : field(open[1]!, inner);
          }
        } else out += char;
      }
    }
    return out;
  };
  const plainly = (char: string) => (char === "{" || char === "}" ? `\\${char}` : char);
  const field = (number: string, name: string) => (number === "0" ? "${}" : `\${${number}:${name}}`);
  return read(false);
}

type Offered = Completion & { class?: string; more?: Promise<SuggestionMore | null> };

function moreAbout(buffer: Buffer, option: Offered, list: number, index: number) {
  option.more ??= quietly<SuggestionMore>(buffer, { ask: "more", list, index });
  return option.more;
}

/** What should be replaced, for servers that say so. */
function insertion(item: Suggestion, doc: Text, asked: number) {
  if (!item.span) return null;
  const from = offsetOf(doc, item.span.from);
  return { from, after: Math.max(0, offsetOf(doc, item.span.to) - asked) };
}

function optionOf(buffer: Buffer, item: Suggestion, list: number, doc: Text, asked: number, word: boolean): Offered {
  const place = insertion(item, doc, asked);
  const option: Offered = {
    // At the start of a word, a name such as `.length` could never fit what is typed.
    label: word && /^\W/.test(item.filter) ? item.label : item.filter,
    displayLabel: item.label,
    detail: item.detail,
    type: item.kind,
    sortText: String(item.index).padStart(6, "0"),
    info: async () => {
      const more = await moreAbout(buffer, option, list, item.index);
      if (!more?.text && !more?.detail) return null;
      const code = more.detail ? `\`\`\`\n${more.detail}\n\`\`\`\n` : "";
      return prose(code + more.text);
    },
    apply: (view, _completion, wordStart, to) => {
      const from = place ? Math.min(place.from, to) : wordStart;
      const end = Math.min(view.state.doc.length, to + (place?.after ?? 0));
      const more = moreAbout(buffer, option, list, item.index);
      if (item.snippet) snippet(template(item.insert))(view, option, from, end);
      else {
        view.dispatch({
          changes: { from, to: end, insert: view.state.toText(item.insert) },
          selection: { anchor: from + item.insert.length },
          userEvent: "input.complete",
          scrollIntoView: true,
        });
      }
      const before = view.state.doc.lineAt(from).number - 1;
      // Such as a missing import. Anything on later lines may have moved meanwhile.
      void more.then((more) => {
        const edits = more?.edits.filter(({ span }) => span.to.line < before || (span.to.line === before && span.to.column === 0));
        if (edits?.length && view.dom.isConnected) {
          view.dispatch({ changes: changesOf(view.state.doc, edits), userEvent: "input.complete" });
        }
      });
    },
  };
  if (item.deprecated) option.class = "deprecated";
  return option;
}

const WORD = /[\p{L}\p{N}_$]+$/u;

function suggest(buffer: Buffer) {
  return async (context: CompletionContext): Promise<CompletionResult | null> => {
    const server = serverOf(buffer.place);
    const able = server && ["ready", "asleep", "starting"].includes(server.phase);
    // Without a server, words of the same file are offered.
    if (!able) return completeAnyWord(context);
    const { state, pos, explicit } = context;
    const word = context.matchBefore(WORD);
    const last = state.sliceDoc(Math.max(0, pos - 1), pos);
    const trigger = !word && server.triggers.includes(last) ? last : null;
    if (!word && !trigger && !explicit) return null;
    const what: CodeAsk = { ask: "complete", at: spotOf(state.doc, pos), trigger };
    const answer = await quietly<Suggestions>(buffer, what);
    if (context.aborted) return null;
    if (!answer?.items.length) return server.phase === "ready" ? null : completeAnyWord(context);
    const start = word?.from ?? pos;
    const first = answer.items[0]?.span && offsetOf(state.doc, answer.items[0].span.from);
    const from = first !== null && first !== undefined && first <= pos ? first : start;
    const options = answer.items.map((item) =>
      optionOf(buffer, item, answer.list, state.doc, pos, from === start),
    );
    // With more to find, every letter asks again.
    return { from, options, ...(answer.more ? {} : { validFor: /^[\p{L}\p{N}_$]*$/u }) };
  };
}

// ----- explanations -----

const explain = (buffer: Buffer) =>
  hoverTooltip(
    async (view, pos): Promise<Tooltip | null> => {
      const word = view.state.wordAt(pos);
      // While a program is paused, its values are shown instead.
      if (!word || !serverOf(buffer.place) || isPaused()) return null;
      const text = await quietly<string>(buffer, { ask: "hover", at: spotOf(view.state.doc, pos) });
      if (!text) return null;
      return { pos: word.from, end: word.to, above: true, create: () => prose(text) };
    },
    { hoverTime: 400, hideOnChange: true },
  );

type Help = { help: CallHelp; at: number };
const setHelp = StateEffect.define<Help | null>();
const helpField = StateField.define<Help | null>({
  create: () => null,
  update(value, transaction) {
    for (const effect of transaction.effects) if (effect.is(setHelp)) return effect.value;
    return value && transaction.docChanged ? { ...value, at: transaction.changes.mapPos(value.at) } : value;
  },
  provide: (self) =>
    showTooltip.from(self, (value) =>
      value && { pos: value.at, above: true, create: () => drawHelp(value.help) },
    ),
});

function drawHelp({ label, from, to, text }: CallHelp) {
  const note = prose(text);
  const line = document.createElement("code");
  line.className = "call-line";
  const now = document.createElement("b");
  now.textContent = label.slice(from, to);
  line.append(label.slice(0, from), now, label.slice(to));
  note.dom.prepend(line);
  return note;
}

function parameters(buffer: Buffer): Extension {
  const ask = async (view: EditorView) => {
    const { state } = view;
    const at = state.selection.main.head;
    const help = await quietly<CallHelp>(buffer, { ask: "call", at: spotOf(state.doc, at) });
    // Typing went on; the next answer is the right one.
    if (view.state.doc !== state.doc || view.state.selection.main.head !== at) return;
    if (help || view.state.field(helpField, false)) {
      view.dispatch({ effects: setHelp.of(help && { help, at }) });
    }
  };
  const watcher = ViewPlugin.fromClass(
    class {
      timer: ReturnType<typeof setTimeout> | undefined;
      update(update: ViewUpdate) {
        if (!update.docChanged && !update.selectionSet) return;
        const open = update.state.field(helpField, false);
        if (!open) {
          if (!update.transactions.some((one) => one.isUserEvent("input"))) return;
          const at = update.state.selection.main.head;
          const typed = update.state.sliceDoc(Math.max(0, at - 1), at);
          // A bracket that closed itself is after the cursor.
          if (!typed || !serverOf(buffer.place)?.callTriggers.includes(typed)) return;
        }
        clearTimeout(this.timer);
        this.timer = setTimeout(() => void ask(update.view), 60);
      }
      destroy() {
        clearTimeout(this.timer);
      }
    },
  );
  const close = (view: EditorView) => {
    if (!view.state.field(helpField, false)) return false;
    view.dispatch({ effects: setHelp.of(null) });
    return true;
  };
  return [
    helpField,
    watcher,
    Prec.high(keymap.of([{ key: "Escape", run: close }])),
    EditorView.domEventHandlers({ blur: (_event, view) => void close(view) }),
  ];
}

// ----- problems -----

const SEVERITIES = { error: "error", warning: "warning", info: "info", hint: "hint" } as const;

/** Shows what the server found in a file. */
export function markProblems(view: EditorView, place: Place, list: Problem[]) {
  const { doc } = view.state;
  const marks = list.map((problem): Diagnostic => {
    const from = offsetOf(doc, problem.span.from);
    let to = Math.max(from, offsetOf(doc, problem.span.to));
    // An empty place would not be visible.
    if (from === to) to = Math.min(doc.lineAt(from).to, from + 1);
    const mark: Diagnostic = {
      from,
      to,
      severity: SEVERITIES[problem.severity],
      source: problem.source,
      message: problem.text,
    };
    if (problem.unused) mark.markClass = "cm-unused";
    if (problem.severity === "error" || problem.severity === "warning") {
      mark.actions = [
        { name: t("quickFix"), apply: (view, from) => void showFixes(view, place, from) },
        { name: t("fixWithClaude"), apply: () => fixWithClaude(place, [problem]) },
      ];
    }
    return mark;
  });
  view.dispatch(setDiagnostics(view.state, marks));
}

// ----- changes -----

const changesOf = (doc: Text, edits: CodeEdit[]) =>
  edits.map(({ span, text }) => ({
    from: offsetOf(doc, span.from),
    to: offsetOf(doc, span.to),
    insert: text,
  }));

const countOf = (files: FileEdits[]) => files.reduce((sum, file) => sum + file.edits.length, 0);

/** Applies edits to open files, and saves them in others. Returns whether all worked. */
async function apply(project: string, files: FileEdits[]): Promise<boolean> {
  const closed: FileEdits[] = [];
  for (const file of files) {
    const buffer = openBuffer({ project, path: file.path });
    const open = buffer?.file[0]();
    if (buffer && open && !open.readOnly) buffer.change((doc) => changesOf(doc, file.edits));
    else closed.push(file);
  }
  for (const { path, edits } of closed) {
    try {
      const file = await call<FileText>({ call: "readFile", project, path });
      if (file.kind !== "text" || file.cut || file.readOnly || file.unsaved) throw t("cannotChange", { name: path });
      const { doc } = EditorState.create({ doc: file.text });
      const next = EditorState.create({ doc }).update({ changes: changesOf(doc, edits) }).state.doc;
      const { stamp, crlf, encoding } = file;
      const saving = { text: next.toString(), stamp, crlf, encoding, force: false };
      const saved = await call<string | null>({ call: "writeFile", project, path, saving });
      if (saved === null) throw t("cannotChange", { name: path });
    } catch (error) {
      toast(String(error), true);
      return false;
    }
  }
  return true;
}

/** Runs a request that changes files, unless the user typed meanwhile. */
async function edit(view: EditorView, buffer: Buffer, what: CodeAsk): Promise<FileEdits[] | null> {
  const { doc } = view.state;
  const files = await loudly<FileEdits[]>(buffer, what);
  if (!files) return null;
  if (!view.state.doc.eq(doc)) {
    toast(t("textMoved"), true);
    return null;
  }
  return (await apply(buffer.place.project, files)) ? files : null;
}

export async function showFixes(view: EditorView, place: Place, at?: number) {
  const buffer = openBuffer(place);
  if (!buffer) return;
  const { doc, selection } = view.state;
  const from = at ?? selection.main.from;
  const to = at ?? selection.main.to;
  const span = { from: spotOf(doc, from), to: spotOf(doc, to) };
  const fixes = await quietly<Fixes>(buffer, { ask: "fixes", span });
  const touches = (problem: Problem) =>
    offsetOf(doc, problem.span.from) <= to && offsetOf(doc, problem.span.to) >= from;
  const here = problemsOf(place).filter((problem) => problem.severity !== "hint" && touches(problem));
  const items: MenuItem[] = (fixes?.titles ?? []).map((label, index) => ({
    label,
    run: () => void edit(view, buffer, { ask: "fix", list: fixes!.list, index }).then(() => view.focus()),
  }));
  if (here.length) items.push({ label: t("fixWithClaude"), run: () => fixWithClaude(place, here) });
  if (!items.length) return toast(t("noFixes"));
  const point = view.coordsAtPos(from) ?? view.dom.getBoundingClientRect();
  openMenu(new MouseEvent("contextmenu", { clientX: point.left, clientY: point.bottom + 4 }), items);
}

// ----- going to places -----

type Where = "definition" | "typeDefinition" | "implementations" | "references";

export async function find(view: EditorView, place: Place, what: Where, beside = false, pos?: number) {
  const buffer = openBuffer(place);
  if (!buffer) return;
  const { doc } = view.state;
  const head = pos ?? view.state.selection.main.head;
  const at = spotOf(doc, head);
  const places = await loudly<CodePlace[]>(buffer, { ask: what, at });
  if (!places) return;
  if (!places.length) return toast(t(what === "references" ? "noReferences" : "noDefinition"));
  const from = { ...place, line: at.line + 1, column: at.column };
  const [first] = places;
  if (places.length > 1 || !first || what === "references") {
    const word = view.state.wordAt(head);
    const name = word ? view.state.sliceDoc(word.from, word.to) : "";
    return showPlaces(`${t(what)}: ${name}`, place.project, places, from);
  }
  const { span, path } = first;
  const isHere =
    path.toLowerCase() === place.path.toLowerCase() &&
    span.from.line === at.line &&
    span.from.column <= at.column &&
    at.column <= span.to.column;
  // Already there, so the user wants to know who uses it.
  if (isHere && what === "definition") return find(view, place, "references", beside, pos);
  goTo({ project: place.project, path, line: span.from.line + 1, column: span.from.column }, from, { beside });
}

export function rename(view: EditorView, place: Place) {
  const buffer = openBuffer(place);
  const word = view.state.wordAt(view.state.selection.main.head);
  if (!buffer || !word) return;
  const at = spotOf(view.state.doc, word.from);
  const old = view.state.sliceDoc(word.from, word.to);
  setDialog({
    kind: "text",
    title: t("renameSymbol", { name: old }),
    note: t("renameSymbolNote"),
    action: t("rename"),
    value: old,
    run: (name) => {
      if (name === old) return;
      void edit(view, buffer, { ask: "rename", at, name }).then((files) => {
        view.focus();
        if (files) toast(t("renamedCount", { n: countOf(files), files: files.length }));
      });
    },
  });
}

export async function format(view: EditorView, place: Place) {
  const buffer = openBuffer(place);
  if (!buffer) return;
  const unit = view.state.facet(indentUnit);
  const spaces = unit !== "\t";
  await edit(view, buffer, { ask: "format", tab: spaces ? unit.length : view.state.tabSize, spaces });
}

// ----- links while Ctrl is held -----

const setLink = StateEffect.define<{ from: number; to: number } | null>();
const linkMark = Decoration.mark({ class: "cm-code-link" });
const linkField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(value, transaction) {
    for (const effect of transaction.effects) {
      if (effect.is(setLink)) {
        return effect.value ? Decoration.set(linkMark.range(effect.value.from, effect.value.to)) : Decoration.none;
      }
    }
    return value.map(transaction.changes);
  },
  provide: (self) => EditorView.decorations.from(self),
});

function links(place: Place): Extension {
  const show = (view: EditorView, pos: number | null) => {
    const word = pos === null ? null : view.state.wordAt(pos);
    const now = view.state.field(linkField).iter();
    if (!word && !now.value) return;
    if (word && now.value && now.from === word.from && now.to === word.to) return;
    view.dispatch({ effects: setLink.of(word && { from: word.from, to: word.to }) });
  };
  const hide = (_event: Event, view: EditorView) => void show(view, null);
  return [
    linkField,
    EditorView.domEventHandlers({
      mousemove: (event, view) => {
        const wanted = event.ctrlKey && !event.altKey && serverOf(place);
        show(view, wanted ? view.posAtCoords({ x: event.clientX, y: event.clientY }) : null);
      },
      mouseleave: hide,
      keyup: hide,
      blur: hide,
      mousedown: (event, view) => {
        if (!event.ctrlKey || event.altKey || event.button !== 0 || !serverOf(place)) return false;
        const pos = view.posAtCoords({ x: event.clientX, y: event.clientY });
        if (pos === null || !view.state.wordAt(pos)) return false;
        event.preventDefault();
        show(view, null);
        view.dispatch({ selection: { anchor: pos } });
        void find(view, place, "definition", false, pos);
        return true;
      },
    }),
  ];
}

// ----- together -----

/** The menu for the place where the user clicked with the right button. */
export function codeMenu(view: EditorView, place: Place): MenuItem[] {
  if (!serverOf(place)) return [];
  const go = (label: string, note: string, what: Where): MenuItem => ({
    label,
    note,
    run: () => void find(view, place, what),
  });
  return [
    go(t("goToDefinition"), keysOf("definition"), "definition"),
    go(t("goToType"), "", "typeDefinition"),
    go(t("goToImplementations"), keysOf("implementations"), "implementations"),
    go(t("findReferences"), keysOf("references"), "references"),
    { label: t("renameSymbolShort"), note: keysOf("rename"), run: () => rename(view, place) },
    { label: t("quickFix"), note: keysOf("fix"), run: () => void showFixes(view, place) },
    { label: t("formatFile"), note: keysOf("format"), run: () => void format(view, place) },
  ];
}

export function smart(buffer: Buffer): Extension {
  const { place } = buffer;
  const back = (step: -1 | 1) => (view: EditorView) => travel(step, stopAt(place, view));
  const moving = editorKeys({ back: back(-1), forward: back(1) });
  if (!serverLanguage(place.path) || isOutside(place.path)) return [moving, autocompletion({ override: [completeAnyWord] })];
  return [
    moving,
    autocompletion({
      override: [suggest(buffer)],
      optionClass: (option) => (option as Offered).class ?? "",
      maxRenderedOptions: 100,
    }),
    explain(buffer),
    parameters(buffer),
    links(place),
    editorKeys({
      definition: (view) => find(view, place, "definition"),
      references: (view) => find(view, place, "references"),
      implementations: (view) => find(view, place, "implementations"),
      rename: (view) => rename(view, place),
      fix: (view) => showFixes(view, place),
      format: (view) => format(view, place),
    }),
  ];
}
