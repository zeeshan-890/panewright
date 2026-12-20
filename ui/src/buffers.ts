// The text of open files. Several panes can show the same file; they share one buffer.
import { getChunks, getOriginalDoc, unifiedMergeView } from "@codemirror/merge";
import {
  Annotation,
  ChangeSet,
  type ChangeSpec,
  Compartment,
  EditorState,
  type Extension,
  type StateEffect,
  Text,
  Transaction,
} from "@codemirror/state";
import type { EditorView, ViewUpdate } from "@codemirror/view";
import { type Accessor, type Setter, batch, createEffect, createRoot, createSignal, on } from "solid-js";

import { isSmart, onNewHost } from "./code";
import { onStart } from "./debug";
import { type Place, keyOf, onFiles, renamed, setUnsaved } from "./files";
import type { Before } from "./generated/Before";
import type { Encoding } from "./generated/Encoding";
import type { FileText } from "./generated/FileText";
import { attempt, call, pane as paneWith, panes, projectOf, state } from "./store";

/** A change that came from another pane or from the disk, so it must not be passed on again. */
const passedOn = Annotation.define<boolean>();
const comparing = new Compartment();
const locked = new Compartment();
const BACKUP_DELAY = 1000;
const TELL_DELAY = 150;
/** Language servers are not asked about files larger than this. */
const MAX_TOLD = 1_000_000;

type Resting = { state: EditorState; scroll: StateEffect<unknown> | undefined };
type Signal<T> = [Accessor<T>, Setter<T>];

export class Buffer {
  readonly key: string;
  /** The file as it was last read or saved. Null until then. */
  readonly file: Signal<FileText | null> = createSignal<FileText | null>(null);
  readonly problem: Signal<string | null> = createSignal<string | null>(null);
  /** The version on disk, if it changed while there are unsaved changes here. */
  readonly conflict: Signal<FileText | null> = createSignal<FileText | null>(null);
  readonly missing: Signal<boolean> = createSignal(false);
  readonly dirty: Signal<boolean> = createSignal(false);
  /** What Claude's changes are compared with. Undefined if there is nothing to review. */
  readonly before: Signal<string | undefined> = createSignal<string>();
  readonly parts: Signal<number> = createSignal(0);
  /** Panes that use this buffer. */
  readonly users = new Set<string>();

  private doc = Text.empty;
  private saved = Text.empty;
  private stamp: string | null = null;
  private readonly views = new Map<string, EditorView>();
  /** The editors of panes that show another tab now: cursor, undo history, folds and position. */
  private readonly resting = new Map<string, Resting>();
  private backup: ReturnType<typeof setTimeout> | undefined;
  private backedUp = false;
  /** Reading and saving one file never overlap. */
  private last: Promise<unknown> = Promise.resolve();
  private comparesDisk = false;
  /** The text that the language server has. */
  private told: Text | undefined;
  private telling: Promise<unknown> = Promise.resolve();
  private tellSoon: ReturnType<typeof setTimeout> | undefined;

  constructor(readonly place: Place) {
    this.key = keyOf(place);
    void this.refresh();
  }

  private next<T>(run: () => Promise<T>): Promise<T> {
    const result = this.last.then(run, run);
    this.last = result.catch(() => {});
    return result;
  }

  // ----- editors -----

  /** The editor state for a pane, as it was left or new. */
  stateFor(pane: string, extensions: Extension): Resting {
    const left = this.resting.get(pane);
    this.resting.delete(pane);
    if (left) return left;
    const parts = [comparing.of(this.comparison()), locked.of(this.lock()), extensions];
    return { state: EditorState.create({ doc: this.doc, extensions: parts }), scroll: undefined };
  }

  get text() {
    return this.doc.toString();
  }

  show(pane: string, view: EditorView) {
    this.views.set(pane, view);
    this.count(view);
  }

  hide(pane: string) {
    const view = this.views.get(pane);
    if (view) this.resting.set(pane, { state: view.state, scroll: view.scrollSnapshot() });
    this.views.delete(pane);
  }

  leave(pane: string) {
    this.views.delete(pane);
    this.resting.delete(pane);
    this.users.delete(pane);
  }

  /** Changes every editor of this file. */
  private all(change: { changes?: ChangeSet; effects?: StateEffect<unknown>[] }, except?: EditorView) {
    // Undo in one pane must not take back what came from elsewhere.
    const annotations = [passedOn.of(true), Transaction.addToHistory.of(false)];
    for (const view of this.views.values()) {
      if (view !== except) view.dispatch({ ...change, annotations });
    }
    for (const [pane, { state, scroll }] of this.resting) {
      this.resting.set(pane, {
        state: state.update({ ...change, annotations }).state,
        scroll: change.changes ? scroll?.map(change.changes) : scroll,
      });
    }
  }

  /** Called by every editor of this file after each change. */
  updated(update: ViewUpdate) {
    const { view, state } = update;
    const own = !update.transactions.some((one) => one.annotation(passedOn));
    const wasDirty = this.dirty[0]();
    if (own && update.docChanged) {
      this.doc = state.doc;
      this.all({ changes: update.changes }, view);
      this.touched();
      this.changed();
    }
    if (this.before[0]() !== undefined && !this.comparesDisk) this.reviewed(update, own, wasDirty);
    this.count(view);
  }

  private count(view: EditorView) {
    this.parts[1](getChunks(view.state)?.chunks.length ?? 0);
  }

  /** Changes the text as if the user had typed it, so that undo takes it back. */
  change(make: (doc: Text) => ChangeSpec) {
    const changes = ChangeSet.of(make(this.doc), this.doc.length);
    const [view] = this.views.values();
    if (view) {
      view.dispatch({ changes, userEvent: "format" });
      return;
    }
    const [first] = this.resting;
    if (first) this.resting.delete(first[0]);
    this.doc = changes.apply(this.doc);
    this.all({ changes });
    if (first) {
      const [pane, { state, scroll }] = first;
      this.resting.set(pane, { state: state.update({ changes }).state, scroll: scroll?.map(changes) });
    }
    this.touched();
    this.changed();
  }

  // ----- the language server -----

  private changed() {
    clearTimeout(this.tellSoon);
    this.tellSoon = setTimeout(() => void this.tellServer(), TELL_DELAY);
  }

  /** Makes sure that the language server has the newest text. */
  tellServer(): Promise<unknown> {
    clearTimeout(this.tellSoon);
    const file = this.file[0]();
    const fits = file?.kind === "text" && !file.cut && this.doc.length <= MAX_TOLD;
    if (!fits || !isSmart(this.place)) return this.telling;
    // One after the other, because calls that run side by side can overtake each other.
    this.telling = this.telling.then(async () => {
      const doc = this.doc;
      if (this.told === doc) return;
      this.told = doc;
      const text = doc.toString();
      await call({ call: "syncText", ...this.place, text }).catch(() => (this.told = undefined));
    });
    return this.telling;
  }

  /** The host is a new one and knows nothing yet. */
  tellAgain() {
    this.told = undefined;
    void this.tellServer();
  }

  /** The last tab of this file is closed. */
  end() {
    clearTimeout(this.tellSoon);
    void this.telling.then(() => {
      if (this.told) void call({ call: "closeText", ...this.place }).catch(() => {});
    });
  }

  private touched() {
    // Comparing a large text takes a moment, so it waits until the user pauses.
    this.setDirty(true);
    clearTimeout(this.backup);
    this.backup = setTimeout(() => this.settle(), BACKUP_DELAY);
  }

  private settle() {
    clearTimeout(this.backup);
    this.backup = undefined;
    const dirty = !this.doc.eq(this.saved);
    this.setDirty(dirty);
    if (!dirty && !this.backedUp) return;
    this.backedUp = dirty;
    const unsaved = dirty ? { text: this.doc.toString(), stamp: this.stamp } : null;
    void attempt({ call: "keepUnsaved", ...this.place, unsaved });
  }

  /** Backs up what was typed in the last moment, for example before the window closes. */
  flush() {
    if (this.backup !== undefined) this.settle();
  }

  private setDirty(dirty: boolean) {
    if (this.dirty[0]() === dirty) return;
    this.dirty[1](dirty);
    setUnsaved(this.key, dirty || undefined);
  }

  private lock() {
    return EditorState.readOnly.of(this.file[0]()?.readOnly ?? false);
  }

  /** Replaces the text, touching only what differs, so that cursors stay. */
  private replace(text: string) {
    const old = this.doc.toString();
    if (old === text) return;
    let start = 0;
    const shortest = Math.min(old.length, text.length);
    while (start < shortest && old.charCodeAt(start) === text.charCodeAt(start)) start++;
    let end = 0;
    while (
      end < shortest - start &&
      old.charCodeAt(old.length - 1 - end) === text.charCodeAt(text.length - 1 - end)
    )
      end++;
    const insert = Text.of(text.slice(start, text.length - end).split("\n"));
    const changes = ChangeSet.of({ from: start, to: old.length - end, insert }, old.length);
    this.doc = changes.apply(this.doc);
    this.all({ changes });
    this.changed();
  }

  // ----- the disk -----

  /** Reads the file again if it is another version now. */
  refresh() {
    return this.next(async () => {
      let file: FileText;
      try {
        file = await call<FileText>({ call: "readFile", ...this.place });
      } catch (error) {
        if (this.file[0]()) this.missing[1](true);
        else this.problem[1](String(error));
        return;
      }
      batch(() => this.accept(file));
      await this.loadReview();
    });
  }

  private accept(file: FileText) {
    const first = !this.file[0]();
    this.problem[1](null);
    this.missing[1](false);
    if (!first && file.stamp === this.stamp) return;
    if (file.kind !== "text") {
      this.stamp = file.stamp;
      this.file[1](file);
      return;
    }
    const text = Text.of(file.text.split("\n"));
    const unsaved = first ? file.unsaved : null;
    if (!first && !this.doc.eq(this.saved) && !this.doc.eq(text)) {
      this.conflict[1](file);
      return;
    }
    this.take(file, text);
    if (unsaved) {
      this.backedUp = true;
      this.replace(unsaved.text);
      this.setDirty(!this.doc.eq(this.saved));
      // It was written for another version, which is no longer there.
      if (unsaved.stamp !== file.stamp && this.dirty[0]()) this.conflict[1](file);
    }
  }

  /** This is the version that counts now. */
  private take(file: FileText, text: Text) {
    this.stamp = file.stamp;
    this.file[1](file);
    this.saved = text;
    this.replace(file.text);
    this.conflict[1](null);
    this.all({ effects: [locked.reconfigure(this.lock())] });
    this.setDirty(false);
    this.settle();
    void this.tellServer();
  }

  /** Returns whether the file is saved now. */
  save(force = false): Promise<boolean> {
    return this.next(async () => {
      const file = this.file[0]();
      if (!file || file.kind !== "text" || file.readOnly) return false;
      const doc = this.doc;
      const { crlf, encoding } = file;
      const stamp = this.missing[0]() ? null : this.stamp;
      // It checks the file when it is saved, so it must know the same text.
      await this.tellServer();
      const saving = { text: doc.toString(), stamp, crlf, encoding, force };
      const saved = await attempt<string | null>({ call: "writeFile", ...this.place, saving });
      if (saved === undefined) return false;
      if (saved === null) {
        const disk = await call<FileText>({ call: "readFile", ...this.place }).catch(() => null);
        if (disk) this.conflict[1](disk);
        else this.missing[1](true);
        return false;
      }
      batch(() => {
        this.stamp = saved;
        this.saved = doc;
        this.missing[1](false);
        this.conflict[1](null);
        this.showDisk(false);
        this.settle();
      });
      return true;
    });
  }

  /** Saves with other line ends or another encoding. */
  async convert(change: { crlf?: boolean; encoding?: Encoding }) {
    const file = this.file[0]();
    if (!file) return;
    this.file[1]({ ...file, ...change });
    if (!(await this.save())) this.file[1]({ ...file });
  }

  useDisk() {
    const disk = this.conflict[0]();
    if (!disk) return;
    this.showDisk(false);
    batch(() => this.take(disk, Text.of(disk.text.split("\n"))));
  }

  forget() {
    this.replace(this.saved.toString());
    this.settle();
  }

  // ----- comparing -----

  private comparison(): Extension {
    const disk = this.comparesDisk ? this.conflict[0]()?.text : undefined;
    const original = disk ?? this.before[0]();
    if (original === undefined) return [];
    return unifiedMergeView({
      original,
      // A file that Claude created is kept or removed as a whole.
      mergeControls: disk === undefined && !this.review()?.new,
      syntaxHighlightDeletions: true,
      allowInlineDiffs: false,
    });
  }

  private compare(except?: EditorView) {
    this.all({ effects: [comparing.reconfigure(this.comparison())] }, except);
  }

  /** Shows the differences between the text here and the version on disk. */
  showDisk(on: boolean) {
    if (on === this.comparesDisk) return;
    this.comparesDisk = on;
    this.compare();
  }

  review() {
    return state.reviews.find((review) => keyOf(review) === this.key);
  }

  /** Finds out whether Claude's changes to this file wait for the user. */
  async loadReview() {
    const found = this.review()
      ? await call<Before | null>({ call: "reviewBefore", ...this.place }).catch(() => null)
      : null;
    const before = found ? (found.text ?? "") : undefined;
    if (before === this.before[0]()) return;
    this.compareWith(before);
  }

  private compareWith(before: string | undefined, except?: EditorView) {
    // Whoever waits for this must find the editors ready.
    batch(() => {
      this.before[1](before);
      this.compare(except);
    });
  }

  /** Keeps the host informed while the user accepts and rejects parts. */
  private reviewed(update: ViewUpdate, own: boolean, wasDirty: boolean) {
    if (!own || !getChunks(update.state)) return;
    const original = getOriginalDoc(update.state).toString();
    const accepted = original !== this.before[0]();
    const rejected = update.transactions.some((one) => one.isUserEvent("revert"));
    if (!accepted && !rejected) return;
    const done = !getChunks(update.state)?.chunks.length;
    // Not while the editor is still applying the change.
    setTimeout(() => {
      if (accepted) {
        this.compareWith(original, update.view);
      }
      // What the user had not saved before is still for the user to save.
      if (rejected && !wasDirty) void this.save();
      if (done) void this.finishReview();
      else if (accepted) void attempt({ call: "acceptPart", ...this.place, before: original });
    });
  }

  async finishReview() {
    this.compareWith(undefined);
    await attempt({ call: "finishReview", ...this.place });
  }

  /** Puts the file back to what it was before Claude's changes. */
  async undoAll() {
    const before = this.before[0]();
    if (before === undefined) return;
    if (this.review()?.new) {
      if ((await attempt({ call: "deletePath", ...this.place })) === undefined) return;
      this.forget();
      await this.finishReview();
      renamed(this.place, null);
      return;
    }
    this.replace(before);
    this.setDirty(true);
    if (await this.save()) await this.finishReview();
  }
}

// ----- all buffers -----

const buffers = new Map<string, Buffer>();

export function bufferFor(place: Place, pane: string): Buffer {
  const key = keyOf(place);
  let buffer = buffers.get(key);
  if (!buffer) buffers.set(key, (buffer = new Buffer(place)));
  buffer.users.add(pane);
  return buffer;
}

export const openBuffer = (place: Place) => buffers.get(keyOf(place));

/** Forgets files that no pane has open any more, unless they are unsaved. */
function tidy() {
  for (const buffer of buffers.values()) {
    for (const user of buffer.users) {
      const leaf = paneWith(user);
      const same = leaf && projectOf(leaf)?.id === buffer.place.project;
      const path = buffer.place.path.toLowerCase();
      if (!same || !leaf.files.some((file) => file.toLowerCase() === path)) buffer.leave(user);
    }
    if (buffer.users.size) continue;
    buffer.flush();
    if (!buffer.dirty[0]()) {
      buffers.delete(buffer.key);
      buffer.end();
    }
  }
}
createRoot(() => {
  createEffect(on(panes, tidy));
  // Servers may start as soon as the user trusts a folder.
  createEffect(
    on(
      () => state.projects.filter((project) => project.trusted).map((project) => project.id).join(),
      () => buffers.forEach((buffer) => void buffer.tellServer()),
    ),
  );
  createEffect(
    on(
      () => state.reviews.map(keyOf).join(),
      () => buffers.forEach((buffer) => void buffer.loadReview()),
    ),
  );
});

onFiles(({ project, paths, all }) => {
  const changed = paths.map((path) => path.toLowerCase());
  for (const buffer of buffers.values()) {
    if (buffer.place.project !== project) continue;
    const path = buffer.place.path.toLowerCase();
    if (all || changed.some((other) => path === other || path.startsWith(`${other}/`))) {
      void buffer.refresh();
    }
  }
});

onNewHost(() => buffers.forEach((buffer) => buffer.tellAgain()));

// A program starts with what the user sees.
onStart(async (project) => {
  const unsaved = [...buffers.values()].filter((one) => one.place.project === project && one.dirty[0]());
  const saved = await Promise.all(unsaved.map((buffer) => buffer.save()));
  return saved.every(Boolean);
});

const flush = () => buffers.forEach((buffer) => buffer.flush());
addEventListener("blur", flush);
addEventListener("pagehide", flush);
