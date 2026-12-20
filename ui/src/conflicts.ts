// Conflicts of a merge inside a file: what they look like and buttons to solve each one.
import { type EditorState, type Extension, RangeSetBuilder, StateField } from "@codemirror/state";
import { Decoration, type DecorationSet, EditorView, WidgetType } from "@codemirror/view";

import { t } from "./text";

/** Positions of the lines `<<<<<<<`, `|||||||` (not always there), `=======` and `>>>>>>>`. */
type Conflict = { start: number; base: number | undefined; middle: number; end: number };

function find(state: EditorState): Conflict[] {
  const text = state.doc.toString();
  const found: Conflict[] = [];
  const marks = /^(<{7}|\|{7}|={7}|>{7})(?: .*)?$/gm;
  let open: { start: number; base?: number; middle?: number } | undefined;
  for (const mark of text.matchAll(marks)) {
    const at = mark.index;
    if (mark[1] === "<<<<<<<") open = { start: at };
    else if (!open) continue;
    else if (mark[1] === "|||||||") open.base = at;
    else if (mark[1] === "=======") open.middle ??= at;
    else if (open.middle !== undefined) {
      found.push({ start: open.start, base: open.base, middle: open.middle, end: at });
      open = undefined;
    }
  }
  return found;
}

function solve(view: EditorView, start: number, keep: "ours" | "theirs" | "both") {
  const { doc } = view.state;
  const conflict = view.state.field(field).list.find((one) => one.start === start);
  if (!conflict) return;
  const after = (at: number) => Math.min(doc.length, doc.lineAt(at).to + 1);
  const ours = doc.sliceString(after(conflict.start), conflict.base ?? conflict.middle);
  const theirs = doc.sliceString(after(conflict.middle), conflict.end);
  const insert = keep === "ours" ? ours : keep === "theirs" ? theirs : ours + theirs;
  view.dispatch({ changes: { from: start, to: after(conflict.end), insert }, userEvent: "input" });
}

class Buttons extends WidgetType {
  constructor(private readonly start: number) {
    super();
  }
  override eq(other: Buttons) {
    return other.start === this.start;
  }
  override toDOM(view: EditorView) {
    const box = document.createElement("div");
    box.className = "conflict-buttons";
    for (const [keep, label] of [
      ["ours", t("acceptOurs")],
      ["theirs", t("acceptTheirs")],
      ["both", t("acceptBoth")],
    ] as const) {
      const button = box.appendChild(document.createElement("button"));
      button.type = "button";
      button.textContent = label;
      button.onmousedown = (event) => {
        event.preventDefault();
        solve(view, this.start, keep);
      };
    }
    return box;
  }
}

const line = (name: string) => Decoration.line({ class: name });
const LOOKS = { mark: line("conflict-mark"), ours: line("conflict-ours"), theirs: line("conflict-theirs"), base: line("conflict-base") };

function read(state: EditorState): { list: Conflict[]; looks: DecorationSet } {
  const list = find(state);
  const looks = new RangeSetBuilder<Decoration>();
  for (const { start, base, middle, end } of list) {
    looks.add(start, start, Decoration.widget({ widget: new Buttons(start), block: true, side: -1 }));
    for (let at = start; at <= end; ) {
      const here = state.doc.lineAt(at);
      const isMark = [start, base, middle, end].includes(at);
      const part = at < (base ?? middle) ? LOOKS.ours : at < middle ? LOOKS.base : LOOKS.theirs;
      looks.add(at, at, isMark ? LOOKS.mark : part);
      at = here.to + 1;
    }
  }
  return { list, looks: looks.finish() };
}

const field = StateField.define<ReturnType<typeof read>>({
  create: read,
  update(value, transaction) {
    if (!transaction.docChanged) return value;
    if (value.list.length) return read(transaction.state);
    // Looking through a long file at every key would be slow, and only a new mark can matter.
    let added = false;
    transaction.changes.iterChanges((_fromA, _toA, _fromB, _toB, inserted) => {
      added ||= /[<>=]{7}/.test(inserted.toString());
    });
    return added ? read(transaction.state) : value;
  },
  provide: (self) => EditorView.decorations.from(self, (value) => value.looks),
});

export const conflicts: Extension = field;
export const conflictCount = (state: EditorState) => state.field(field, false)?.list.length ?? 0;
