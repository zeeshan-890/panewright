// The editor's side of the debugger: breakpoints beside the lines, where the program is paused, and
// values under the mouse.
import { type Extension, MapMode, StateEffect, StateField } from "@codemirror/state";
import {
  Decoration,
  EditorView,
  GutterMarker,
  type Tooltip,
  ViewPlugin,
  type ViewUpdate,
  gutter,
  hoverTooltip,
} from "@codemirror/view";
import { createComponent, untrack } from "solid-js";
import { render } from "solid-js/web";

import { ValueTree } from "./DebugView";
import { keysOf } from "./keys";
import { editorKeys } from "./editorKeys";
import {
  ask,
  breakpointsOf,
  canPause,
  editBreakpoint,
  evaluate,
  expressionAt,
  frame,
  isPaused,
  program,
  removeBreakpoint,
  setBreakpoints,
  toggleBreakpoint,
  watch,
} from "./debug";
import type { Place } from "./files";
import type { Breakpoint } from "./generated/Breakpoint";
import type { DebugValue } from "./generated/DebugValue";
import { type MenuItem, openMenu } from "./parts";
import { setDialog } from "./store";
import { t } from "./text";

/** A breakpoint with the place it moves to while the user types. */
type Placed = { pos: number; point: Breakpoint };
/** `line` is what the program says, `pos` where that line is after edits. */
type Pause = { line: number; top: boolean; pos?: number } | null;
const setPoints = StateEffect.define<Breakpoint[]>();
const setPause = StateEffect.define<Pause>();

const points = StateField.define<Placed[]>({
  create: () => [],
  update(value, transaction) {
    const { doc } = transaction.state;
    for (const effect of transaction.effects) {
      if (effect.is(setPoints)) {
        const fits = effect.value.filter(({ line }) => line >= 1 && line <= doc.lines);
        return fits.map((point) => ({ pos: doc.line(point.line).from, point }));
      }
    }
    if (!transaction.docChanged || !value.length) return value;
    return value.map(({ pos, point }) => ({ pos: transaction.changes.mapPos(pos, 1, MapMode.Simple) ?? pos, point }));
  },
});
const pause = StateField.define<Pause>({
  create: () => null,
  update(value, transaction) {
    const { doc } = transaction.state;
    for (const effect of transaction.effects) {
      if (!effect.is(setPause)) continue;
      const at = effect.value;
      return at && at.line >= 1 && at.line <= doc.lines ? { ...at, pos: doc.line(at.line).from } : null;
    }
    if (value?.pos === undefined || !transaction.docChanged) return value;
    return { ...value, pos: transaction.changes.mapPos(value.pos, 1) };
  },
  provide: (self) =>
    EditorView.decorations.compute([self, "doc"], (state) => {
      const at = state.field(self);
      if (at?.pos === undefined) return Decoration.none;
      const mark = Decoration.line({ class: at.top ? "cm-paused" : "cm-paused caller" });
      return Decoration.set(mark.range(state.doc.lineAt(at.pos).from));
    }),
});

class Dot extends GutterMarker {
  constructor(readonly kind: string) {
    super();
  }
  override eq(other: Dot) {
    return other.kind === this.kind;
  }
  override toDOM() {
    const dot = document.createElement("span");
    dot.className = `cm-dot ${this.kind}`;
    return dot;
  }
}
const kindOf = (point: Breakpoint | undefined, at: "" | "here" | "caller") => {
  const base = !point ? "" : point.log ? "log" : point.condition ? "condition" : "plain";
  const state = !point ? "" : !point.enabled ? "off" : point.refused ? "refused" : "";
  return [base, state, at].filter(Boolean).join(" ");
};

/** The lines of breakpoints as they are in the editor now. */
const linesNow = (view: EditorView) =>
  view.state.field(points).map(({ pos, point }) => ({ ...point, line: view.state.doc.lineAt(pos).number }));

/** Tells the host where breakpoints are after the user edited the text. */
const follow = (place: Place) =>
  ViewPlugin.fromClass(
    class {
      timer: ReturnType<typeof setTimeout> | undefined;
      update(update: ViewUpdate) {
        if (!update.docChanged || !update.state.field(points).length) return;
        clearTimeout(this.timer);
        this.timer = setTimeout(() => {
          const now = linesNow(update.view);
          const known = breakpointsOf(place);
          const moved = now.length !== known.length || now.some((one) => !known.some((old) => old.line === one.line));
          if (moved) setBreakpoints(place, () => now);
        }, 300);
      }
      destroy() {
        clearTimeout(this.timer);
      }
    },
  );

function askFor(place: Place, line: number, what: "condition" | "log") {
  const old = breakpointsOf(place).find((point) => point.line === line);
  setDialog({
    kind: "text",
    title: t(what === "condition" ? "pointCondition" : "pointLog"),
    note: t(what === "condition" ? "pointConditionNote" : "pointLogNote"),
    action: t("save"),
    value: old?.[what] ?? "",
    optional: true,
    run: (text) => editBreakpoint(place, line, { [what]: text || null, enabled: true }),
  });
}

export function pointMenu(place: Place, line: number): MenuItem[] {
  const old = breakpointsOf(place).find((point) => point.line === line);
  return [
    old
      ? { label: t("removePoint"), note: keysOf("breakpoint"), run: () => removeBreakpoint(place, line) }
      : { label: t("addPoint"), note: keysOf("breakpoint"), run: () => toggleBreakpoint(place, line) },
    ...(old
      ? [{ label: t(old.enabled ? "pointOff" : "pointOn"), run: () => editBreakpoint(place, line, { enabled: !old.enabled }) }]
      : []),
    { label: t("pointCondition"), run: () => askFor(place, line, "condition") },
    { label: t("pointLog"), run: () => askFor(place, line, "log") },
  ];
}

/** What a right click in the text offers while a program is paused. */
export function valueMenu(view: EditorView, place: Place): MenuItem[] {
  if (!isPaused() || program()?.project !== place.project) return [];
  const text = expressionOf(view, view.state.selection.main.head)?.text;
  if (!text) return [];
  return [
    { label: t("evaluate"), run: () => void evaluate(text) },
    { label: t("addWatch"), run: () => watch(text) },
  ];
}

function expressionOf(view: EditorView, pos: number) {
  const { from, to, empty } = view.state.selection.main;
  // What the user selected can be more than a name.
  if (!empty && pos >= from && pos <= to && view.state.doc.lineAt(from).to >= to) {
    return { from, to, text: view.state.sliceDoc(from, to).trim() };
  }
  const line = view.state.doc.lineAt(pos);
  const found = expressionAt(line.text, pos - line.from);
  return found && { from: line.from + found.from, to: line.from + found.to, text: line.text.slice(found.from, found.to) };
}

const values = (place: Place) =>
  hoverTooltip(
    async (view, pos): Promise<Tooltip | null> => {
      const at = frame()?.id;
      if (!at || program()?.project !== place.project) return null;
      const here = expressionOf(view, pos);
      if (!here?.text) return null;
      const what = { ask: "evaluate", frame: at, text: here.text, show: false } as const;
      const value = await ask<DebugValue>(what).catch(() => null);
      if (!value) return null;
      const create = () => {
        const dom = document.createElement("div");
        dom.className = "value-note";
        const destroy = render(() => createComponent(ValueTree, { value }), dom);
        return { dom, destroy };
      };
      return { pos: here.from, end: here.to, above: true, create };
    },
    { hoverTime: 300, hideOnChange: true },
  );

/** Brings an editor up to date with breakpoints and the paused program. */
export function showPoints(view: EditorView, place: Place) {
  const now = linesNow(view);
  const list = breakpointsOf(place);
  const same =
    now.length === list.length &&
    now.every((one, at) => Object.keys(one).every((key) => one[key as "line"] === list[at]?.[key as "line"]));
  // The editor's listeners read signals, which must not become reasons to run this again.
  const effects = setPoints.of(list.map((point) => ({ ...point })));
  if (!same) untrack(() => view.dispatch({ effects }));
}
export function showPause(view: EditorView, place: Place) {
  const at = frame();
  const here = at?.path?.toLowerCase() === place.path.toLowerCase() && program()?.project === place.project;
  const next = here && at ? { line: at.line, top: at.id === program()?.frames[0]?.id } : null;
  const old = view.state.field(pause);
  if (old?.line === next?.line && old?.top === next?.top) return;
  untrack(() => view.dispatch({ effects: setPause.of(next) }));
}

export function pausing(place: Place): Extension {
  const lineAt = (view: EditorView, block: { from: number }) => view.state.doc.lineAt(block.from).number;
  const beside = gutter({
    class: "cm-points",
    renderEmptyElements: true,
    lineMarker: (view, block) => {
      const line = lineAt(view, block);
      const at = view.state.field(pause);
      const point = linesNow(view).find((one) => one.line === line);
      const paused = at?.pos !== undefined && view.state.doc.lineAt(at.pos).number === line;
      const here = !paused ? "" : at.top ? "here" : "caller";
      return point || here ? new Dot(kindOf(point, here)) : null;
    },
    lineMarkerChange: (update) =>
      update.startState.field(points) !== update.state.field(points) ||
      update.startState.field(pause) !== update.state.field(pause),
    initialSpacer: () => new Dot("plain"),
    domEventHandlers: {
      mousedown: (view, block, event) => {
        if ((event as MouseEvent).button === 0) toggleBreakpoint(place, lineAt(view, block));
        return true;
      },
      contextmenu: (view, block, event) => {
        event.stopPropagation();
        openMenu(event as MouseEvent, pointMenu(place, lineAt(view, block)));
        return true;
      },
    },
  });
  const toggle = (view: EditorView) => {
    toggleBreakpoint(place, view.state.doc.lineAt(view.state.selection.main.head).number);
    return true;
  };
  return [
    points,
    pause,
    values(place),
    canPause(place) ? [beside, follow(place), editorKeys({ breakpoint: toggle })] : [],
  ];
}
