// Two versions of a file, one above the other or side by side.
import { syntaxHighlighting } from "@codemirror/language";
import { MergeView, getChunks, getOriginalDoc, goToNextChunk, goToPreviousChunk, unifiedMergeView } from "@codemirror/merge";
import { gotoLine, highlightSelectionMatches, openSearchPanel, search, searchKeymap } from "@codemirror/search";
import { EditorState, type Extension } from "@codemirror/state";
import { EditorView, drawSelection, highlightSpecialChars, keymap, lineNumbers } from "@codemirror/view";
import { defaultKeymap } from "@codemirror/commands";
import { Show, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";

import { openFile, setWantsFocus, wantsFocus } from "./files";
import { hint } from "./keys";
import { editorKeys } from "./editorKeys";
import type { FileText } from "./generated/FileText";
import type { GitSides } from "./generated/GitSides";
import { type Diff, discard, doGit, gitOf, looksOf, openDiff, ownPath, refreshGit, setSideBySide, sideBySide } from "./git";
import { bright, colours, languageOf, look, wrapped } from "./look";
import { IconButton } from "./parts";
import { attempt, call, setDialog, toast } from "./store";
import { plain, t } from "./text";

const same = (one: GitSides | undefined, other: GitSides) =>
  one?.before === other.before && one.after === other.after && one.binary === other.binary;

export function DiffView(props: { leaf: string; project: string; diff: Diff }) {
  let box!: HTMLDivElement;
  const { project, diff } = props;
  const [sides, setSides] = createSignal<GitSides>();
  const [problem, setProblem] = createSignal<string>();
  const [parts, setParts] = createSignal(0);
  const status = () => gitOf(project)?.status;
  const file = createMemo(() => status()?.files.find((file) => file.path === diff.path));
  /** The path in the project, if the file is there. */
  const own = () => {
    const now = status();
    return now ? ownPath(now, diff.path) : undefined;
  };
  let view: EditorView | undefined;
  let gone = false;

  const load = async () => {
    const request = { call: "gitCompare", project, ...diff } as const;
    try {
      const next = await call<GitSides>(request);
      if (gone) return;
      setProblem(undefined);
      if (!same(shown(), next)) setSides(next);
    } catch (error) {
      setProblem(String(error));
    }
  };
  // A commit never changes; the others can with every look at the repository.
  createEffect(on(() => (diff.compare.of === "commit" ? 0 : looksOf(project)), () => void load()));

  /** What is on screen now, which is ahead of `sides` after a part was staged. */
  const shown = (): GitSides | undefined => {
    const last = sides();
    if (!last || !view || sideBySide() === "on" || last.before === null || last.after === null) return last;
    return { ...last, before: getOriginalDoc(view.state).toString(), after: view.state.doc.toString() };
  };

  // ----- parts -----

  const stagePart = async (text: string) => {
    await doGit(project, { git: "stageText", path: diff.path, text });
  };
  /** Takes a part out of the file on disk, if that is still what is shown here. */
  const discardPart = async (before: string, text: string) => {
    const path = own();
    if (path === undefined) return;
    const now = await attempt<FileText>({ call: "readFile", project, path });
    if (now?.text === before) {
      const { stamp, crlf, encoding } = now;
      const saving = { text, stamp, crlf, encoding, force: false };
      const saved = await attempt<string | null>({ call: "writeFile", project, path, saving });
      if (saved) return refreshGit(project);
    }
    if (now) toast(t("changedMeanwhile"), true);
    setSides(undefined);
    await load();
  };
  const controls = (type: "accept" | "reject", run: (event: MouseEvent) => void): HTMLElement => {
    const { of } = diff.compare;
    const button = document.createElement("button");
    button.type = "button";
    button.name = type;
    // Only the buttons that make sense here are shown.
    button.hidden = of === "staged" ? type === "accept" : type === "reject" && own() === undefined;
    button.textContent = of === "staged" ? t("unstagePart") : t(type === "accept" ? "stagePart" : "discardPart");
    button.onmousedown = (event) => {
      event.preventDefault();
      if (of === "staged" || type === "accept") return run(event);
      setDialog({
        kind: "confirm",
        title: t("discardPartAsk"),
        note: t("discardPartNote"),
        action: t("discard"),
        run: () => run(event),
      });
    };
    return button;
  };

  // ----- the editors -----

  const build = (now: GitSides, split: boolean) => {
    const before = now.before ?? "";
    const after = now.after ?? "";
    const step = [
      editorKeys({
        nextChange: goToNextChunk,
        previousChange: goToPreviousChunk,
        goToLine: gotoLine,
        find: openSearchPanel,
      }),
      keymap.of([...defaultKeymap, ...searchKeymap]),
    ];
    const common = (support: Extension): Extension => [
      step,
      lineNumbers(),
      highlightSpecialChars(),
      drawSelection(),
      highlightSelectionMatches(),
      search({ top: true }),
      syntaxHighlighting(colours),
      EditorState.readOnly.of(true),
      support,
      wrapped(),
      bright(project),
      look,
    ];
    // A new or deleted file is staged as a whole.
    const inParts = diff.compare.of !== "commit" && now.before !== null && now.after !== null;
    const told = EditorView.updateListener.of((update) => {
      setParts(getChunks(update.state)?.chunks.length ?? 0);
      for (const one of update.transactions) {
        if (one.isUserEvent("accept")) void stagePart(getOriginalDoc(update.state).toString());
        if (!one.isUserEvent("revert")) continue;
        const text = update.state.doc.toString();
        if (diff.compare.of === "staged") void stagePart(text);
        else void discardPart(update.startState.doc.toString(), text);
      }
    });
    return (support: Extension) => {
      if (split) {
        const merge = new MergeView({
          a: { doc: before, extensions: common(support) },
          b: { doc: after, extensions: [common(support), told] },
          parent: box,
          collapseUnchanged: { margin: 3, minSize: 8 },
        });
        return { view: merge.b, scroller: merge.dom, end: () => merge.destroy() };
      }
      const unified = unifiedMergeView({
        original: before,
        mergeControls: inParts ? controls : false,
        syntaxHighlightDeletions: true,
        allowInlineDiffs: false,
        collapseUnchanged: { margin: 3, minSize: 8 },
      });
      const one = new EditorView({ doc: after, extensions: [common(support), told, unified], parent: box });
      return { view: one, scroller: one.scrollDOM, end: () => one.destroy() };
    };
  };

  let scrolled = 0;
  createEffect(
    on([sides, sideBySide, wrapped, bright], ([now, split]) => {
      if (!now || now.binary) return;
      let end = () => {};
      let closed = false;
      const make = build(now, split === "on");
      const show = (support: Extension) => {
        if (closed) return;
        const made = make(support);
        ({ view } = made);
        const chunks = getChunks(made.view.state)?.chunks;
        setParts(chunks?.length ?? 0);
        const remember = () => (scrolled = made.scroller.scrollTop);
        if (scrolled) requestAnimationFrame(() => (made.scroller.scrollTop = scrolled));
        made.scroller.addEventListener("scroll", remember);
        if (wantsFocus() === props.leaf) {
          setWantsFocus(null);
          made.view.focus();
        }
        end = () => {
          view = undefined;
          made.end();
        };
      };
      // Without colours if the language cannot be loaded.
      const language = languageOf(diff.path)?.load() ?? Promise.resolve([]);
      void language.then(show, () => show([]));
      onCleanup(() => {
        closed = true;
        end();
      });
    }),
  );
  createEffect(() => {
    if (wantsFocus() !== props.leaf || !view) return;
    setWantsFocus(null);
    view.focus();
  });
  onCleanup(() => (gone = true));

  const go = (step: typeof goToNextChunk) => {
    if (!view) return;
    step(view);
    view.focus();
  };
  const nothing = () => {
    const now = sides();
    return !!now && !now.binary && now.before === now.after;
  };
  /** From staged to not staged and back. */
  const other = () => {
    const there = file();
    if (diff.compare.of === "work") return there?.staged ? ("staged" as const) : undefined;
    return there?.changed ? ("work" as const) : undefined;
  };
  return (
    <>
      <div class="file-notice review">
        <span class="target" title={diff.path}>
          {diff.from ? `${plain(diff.from)} → ` : ""}
          {plain(diff.path)}
        </span>
        <span class="faint">{t("partCount", { n: parts() })}</span>
        <IconButton icon="up" label={`${t("previousChange")}${hint("previousChange")}`} onClick={() => go(goToPreviousChunk)} />
        <IconButton icon="chevron" class="down" label={`${t("nextChange")}${hint("nextChange")}`} onClick={() => go(goToNextChunk)} />
        <IconButton
          icon="right"
          label={t("sideBySide")}
          pressed={sideBySide() === "on"}
          onClick={() => setSideBySide(sideBySide() === "on" ? "off" : "on")}
        />
        <Show when={own() !== undefined && sides()?.after !== null}>
          <IconButton
            icon="file"
            label={t("openFile")}
            onClick={() => {
              const path = own();
              const at = view?.state.doc.lineAt(view.state.selection.main.head).number;
              if (path !== undefined) openFile({ project, path }, { focus: true, line: at });
            }}
          />
        </Show>
        <Show when={diff.compare.of !== "commit" && file()}>
          {(file) => (
            <div class="buttons">
              <Show when={other()}>
                {(of) => (
                  <button type="button" onClick={() => openDiff(project, { ...diff, compare: { of: of() } })}>
                    {t(of() === "staged" ? "showStaged" : "showNotStaged")}
                  </button>
                )}
              </Show>
              <Show
                when={diff.compare.of === "work"}
                fallback={
                  <Show when={file().staged}>
                    <button
                      type="button"
                      onClick={() =>
                        void doGit(project, { git: "unstage", paths: diff.from ? [diff.path, diff.from] : [diff.path] })
                      }
                    >
                      {t("unstage")}
                    </button>
                  </Show>
                }
              >
                <Show when={file().changed}>
                  <button type="button" onClick={() => discard(project, [file()])}>
                    {t("discard")}
                  </button>
                  <button type="button" class="primary" onClick={() => void doGit(project, { git: "stage", paths: [diff.path] })}>
                    {t("stage")}
                  </button>
                </Show>
              </Show>
            </div>
          )}
        </Show>
      </div>
      <div class="file-body">
        <div ref={box} class="editor compared" classList={{ split: sideBySide() === "on" }} dir="ltr" />
        <Show when={problem() ?? (sides()?.binary ? t("notText") : nothing() ? t("noDifference") : sides() ? undefined : t("loading"))}>
          {(text) => (
            <p class="empty diff-empty" dir="auto">
              {text()}
            </p>
          )}
        </Show>
      </div>
    </>
  );
}
