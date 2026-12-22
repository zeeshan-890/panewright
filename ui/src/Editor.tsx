// The files part of a pane: tabs and the editor. Loaded on first use, because CodeMirror is large.
import {
  closeBrackets,
  closeBracketsKeymap,
  completionKeymap,
} from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import {
  bracketMatching,
  foldGutter,
  foldKeymap,
  indentOnInput,
  indentUnit,
  syntaxHighlighting,
} from "@codemirror/language";
import { goToNextChunk, goToPreviousChunk } from "@codemirror/merge";
import { gotoLine, highlightSelectionMatches, openSearchPanel, search, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState, type Extension, Prec } from "@codemirror/state";
import {
  EditorView,
  crosshairCursor,
  drawSelection,
  dropCursor,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightSpecialChars,
  keymap,
  lineNumbers,
  rectangularSelection,
  tooltips,
} from "@codemirror/view";
import { showMinimap } from "@replit/codemirror-minimap";
import { For, Match, Show, Switch, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";

import { DiffView } from "./Diff";
import { chordOf, commandsFor, hint, keysOf } from "./keys";
import { editorKeys } from "./editorKeys";
import { showHistory } from "./GitView";
import { ProblemCount, ServerOffer, ServerState } from "./Problems";
import { Markdown } from "./Markdown";
import { change, chooseTab, copyText, focusTool, showAlone } from "./actions";
import { type Buffer, bufferFor, openBuffer } from "./buffers";
import { problemsOf } from "./code";
import { conflictCount, conflicts } from "./conflicts";
import {
  type Place,
  folderOf,
  fullPath,
  isFormatted,
  isMarkdown,
  jump,
  keyOf,
  mention,
  minimap,
  nameOf,
  openFile,
  setJump,
  setView,
  setWantsFocus,
  setWrap,
  unsaved,
  wantsFocus,
  wrap,
} from "./files";
import type { Encoding } from "./generated/Encoding";
import { askAboutConflicts, conflictIn, diffTitle, doGit, gitOf, markSolved, openDiff, readDiff } from "./git";
import type { Leaf } from "./layout";
import { bright, colours, languageOf, look, wrapped } from "./look";
import { IconButton, Menu, type MenuItem, openMenu } from "./parts";
import { FileIcon } from "./fileIcons";
import { codeMenu, markProblems, smart } from "./smart";
import { pausing, showPause, showPoints, valueMenu } from "./points";
import { attempt, focused, pane, panes, projectOf, setDialog } from "./store";
import { plain, t } from "./text";

const language = new Compartment();
const wrapping = new Compartment();
const overview = new Compartment();
const brightness = new Compartment();
const telling = new Compartment();

const overviewed = () =>
  minimap() === "on"
    ? showMinimap.of({ create: () => ({ dom: document.createElement("div") }), showOverlay: "always" })
    : [];
/** Files use spaces or tabs of their own; new lines should look like the old ones. */
function indentOf(text: string): string {
  if (/^\t/m.test(text.slice(0, 20_000))) return "\t";
  const widths = [...text.slice(0, 20_000).matchAll(/^( {2,8})\S/gm)].map(([, spaces]) => spaces!.length);
  const least = widths.length ? Math.min(...widths) : 4;
  return " ".repeat(least === 3 ? 4 : least);
}

const everyEditor: Extension = [
  lineNumbers(),
  highlightActiveLineGutter(),
  highlightSpecialChars(),
  history(),
  foldGutter({
    markerDOM: (open) => {
      const mark = document.createElement("span");
      mark.className = open ? "fold-mark" : "fold-mark shut";
      return mark;
    },
  }),
  drawSelection(),
  dropCursor(),
  EditorState.allowMultipleSelections.of(true),
  // As in VS Code: Alt adds cursors, Shift+Alt selects a rectangle.
  EditorView.clickAddsSelectionRange.of((event) => event.altKey && !event.shiftKey),
  rectangularSelection({ eventFilter: (event) => event.altKey && event.shiftKey }),
  crosshairCursor(),
  indentOnInput(),
  syntaxHighlighting(colours),
  bracketMatching(),
  closeBrackets(),
  highlightActiveLine(),
  highlightSelectionMatches(),
  conflicts,
  // Otherwise they would be cut at the edge of a small pane.
  tooltips({ parent: document.body }),
  search({ top: true }),
  keymap.of([
    ...closeBracketsKeymap,
    ...defaultKeymap,
    ...searchKeymap,
    ...historyKeymap,
    ...foldKeymap,
    ...completionKeymap,
    indentWithTab,
  ]),
  look,
];

const phrases = () =>
  EditorState.phrases.of({
    Accept: t("accept"),
    Reject: t("reject"),
    Find: t("search"),
    Replace: t("replaceWith"),
    next: t("next"),
    previous: t("previous"),
    all: t("selectAll"),
    "match case": t("matchCase"),
    "by word": t("wholeWord"),
    regexp: t("pattern"),
    replace: t("replace"),
    "replace all": t("replaceAll"),
    close: t("close"),
    "Go to line": t("goToLine"),
    go: t("go"),
  });

// ----- one file -----

const ENCODINGS: Record<Encoding, string> = {
  utf8: "UTF-8",
  utf8bom: "UTF-8 BOM",
  utf16le: "UTF-16 LE",
  utf16be: "UTF-16 BE",
  western: "Windows-1252",
};

type Cursor = { line: number; column: number; selected: number };

/** `#L3` or `#L3-9` for what is selected. */
function selectedLines(view: EditorView): string {
  const { from, to, empty } = view.state.selection.main;
  if (empty) return "";
  const first = view.state.doc.lineAt(from).number;
  const last = view.state.doc.lineAt(to);
  // A selection that ends at the start of a line does not include that line.
  const end = last.from === to && last.number > first ? last.number - 1 : last.number;
  return end === first ? `#L${first}` : `#L${first}-${end}`;
}

function Text(props: { leaf: string; buffer: Buffer; onCursor: (at: Cursor, state: EditorState) => void; onView: (view: EditorView) => void }) {
  let box!: HTMLDivElement;
  const { buffer, leaf } = props;
  const { path } = buffer.place;

  onMount(() => {
    const tell = (state: EditorState) => {
      const { head, from, to } = state.selection.main;
      const line = state.doc.lineAt(head);
      props.onCursor({ line: line.number, column: head - line.from + 1, selected: to - from }, state);
    };
    const own = editorKeys({
      save: () => void buffer.save(),
      wrap: () => setWrap(wrap() === "on" ? "off" : "on"),
      mention: (view) => mention(buffer.place, selectedLines(view)),
      nextChange: goToNextChunk,
      previousChange: goToPreviousChunk,
      goToLine: gotoLine,
      find: openSearchPanel,
      replace: openSearchPanel,
    });
    const indent = indentOf(buffer.text);
    const { state, scroll } = buffer.stateFor(leaf, [
      own,
      language.of([]),
      wrapping.of([]),
      overview.of([]),
      brightness.of([]),
      telling.of([]),
      indentUnit.of(indent),
      EditorState.tabSize.of(4),
      phrases(),
      smart(buffer),
      // Before the line numbers, as in VS Code.
      Prec.high(pausing(buffer.place)),
      everyEditor,
      EditorView.contentAttributes.of({ "aria-label": nameOf(path) }),
      EditorView.updateListener.of((update) => {
        buffer.updated(update);
      }),
    ]);
    const view = new EditorView({ state, parent: box, scrollTo: scroll as never });
    buffer.show(leaf, view);
    tell(view.state);
    // The state outlives this view when the user changes tabs, so this part is always new.
    const told = EditorView.updateListener.of((update) => {
      if (update.docChanged || update.selectionSet) tell(update.state);
    });
    view.dispatch({ effects: telling.reconfigure(told) });
    props.onView(view);

    let gone = false;
    let marked = true;
    if (language.get(view.state) instanceof Array) {
      // A file that cannot be highlighted is still shown.
      languageOf(path)
        ?.load()
        .then((support) => !gone && view.dispatch({ effects: language.reconfigure(support) }))
        .catch(() => {});
    }
    createEffect(() => view.dispatch({ effects: wrapping.reconfigure(wrapped()) }));
    createEffect(() => view.dispatch({ effects: overview.reconfigure(overviewed()) }));
    createEffect(() => view.dispatch({ effects: brightness.reconfigure(bright(buffer.place.project)) }));
    createEffect(() => {
      const list = problemsOf(buffer.place);
      // An editor without problems needs no marks at all.
      if (list.length || marked) markProblems(view, buffer.place, list);
      marked = list.length > 0;
    });
    createEffect(() => showPoints(view, buffer.place));
    createEffect(() => showPause(view, buffer.place));
    createEffect(() => {
      const to = jump();
      if (!to || to.key !== buffer.key || to.pane !== leaf) return;
      const line = view.state.doc.line(Math.max(1, Math.min(view.state.doc.lines, to.line)));
      const anchor = Math.min(line.to, line.from + to.column);
      const head = Math.min(line.to, anchor + to.length);
      view.dispatch({
        selection: { anchor, head },
        effects: EditorView.scrollIntoView(anchor, to.near ? { y: "nearest", yMargin: 90 } : { y: "center" }),
      });
      setJump(null);
    });
    createEffect(() => {
      const nothing = document.activeElement === document.body && focused() === leaf;
      if (wantsFocus() !== leaf && !nothing) return;
      setWantsFocus(null);
      view.focus();
    });
    onCleanup(() => {
      gone = true;
      buffer.hide(leaf);
      view.destroy();
    });
  });
  const menu = (event: MouseEvent) => {
    const view = EditorView.findFromDOM(box);
    const pos = view?.posAtCoords({ x: event.clientX, y: event.clientY });
    if (!view || pos == null) return;
    const { from, to } = view.state.selection.main;
    if (pos < from || pos > to) view.dispatch({ selection: { anchor: pos } });
    const { main } = view.state.selection;
    const text = view.state.sliceDoc(main.from, main.to);
    const paste = async () => {
      const text = await navigator.clipboard.readText().catch(() => "");
      view.dispatch(view.state.replaceSelection(text), { userEvent: "input.paste", scrollIntoView: true });
      view.focus();
    };
    const locked = view.state.readOnly;
    const cut = () => {
      void copyText(text);
      view.dispatch(view.state.replaceSelection(""), { userEvent: "delete.cut" });
    };
    openMenu(event, [
      ...valueMenu(view, buffer.place),
      ...codeMenu(view, buffer.place),
      { label: t("mention"), note: keysOf("mention"), run: () => mention(buffer.place, selectedLines(view)) },
      { label: t("cut"), note: "Ctrl+X", disabled: !text || locked, run: cut },
      { label: t("copy"), note: "Ctrl+C", disabled: !text, run: () => void copyText(text) },
      { label: t("paste"), note: "Ctrl+V", disabled: locked, run: () => void paste() },
    ]);
  };
  return <div ref={box} class="editor" dir="ltr" onContextMenu={menu} />;
}

function Notice(props: { text: string; actions?: { label: string; run: () => void; primary?: boolean }[] }) {
  return (
    <div class="file-notice" role="status">
      <span dir="auto">{props.text}</span>
      <div class="buttons">
        <For each={props.actions}>
          {(action) => (
            <button type="button" class={action.primary ? "primary" : ""} onClick={action.run}>
              {action.label}
            </button>
          )}
        </For>
      </div>
    </div>
  );
}

function FileView(props: { leaf: Leaf; place: Place }) {
  const buffer = bufferFor(props.place, props.leaf.id);
  const { path } = props.place;
  const [file] = buffer.file;
  const [cursor, setCursor] = createSignal<Cursor>({ line: 1, column: 1, selected: 0 });
  const [comparing, setComparing] = createSignal(false);
  const [unsolved, setUnsolved] = createSignal(0);
  const found = createMemo(() => problemsOf(props.place).filter((one) => one.severity !== "hint"));
  const countOf = (kind: string) => found().filter((one) => one.severity === kind).length;
  const conflicted = createMemo(() => conflictIn(props.place));
  const gitPath = () => (gitOf(props.place.project)?.status?.inside ?? "") + path;
  const takeSide = (ours: boolean) =>
    void doGit(props.place.project, { git: "takeSide", paths: [gitPath()], ours });
  const solved = async () => {
    if (buffer.dirty[0]() && !(await buffer.save())) return;
    await markSolved(props.place.project, [gitPath()]);
  };
  let view: EditorView | undefined;
  const kind = createMemo(() => file()?.kind);
  const rendered = createMemo(() => isMarkdown(path) && isFormatted(buffer.place));
  const text = createMemo(() => (file(), rendered() ? buffer.text : ""));
  const compare = (on: boolean) => {
    setComparing(on);
    buffer.showDisk(on);
  };
  onCleanup(() => comparing() && compare(false));

  const step = (go: typeof goToNextChunk) => {
    if (!view) return;
    go(view);
    view.focus();
  };
  // A review starts at the first change, not at the start of a long file.
  const reviewing = createMemo(() => buffer.before[0]() !== undefined);
  const start = (editor: EditorView) => {
    view = editor;
    if (reviewing() && editor.state.selection.main.head === 0 && !jump()) {
      requestAnimationFrame(() => view === editor && goToNextChunk(editor));
    }
  };
  createEffect(on(reviewing, (now) => now && view && start(view), { defer: true }));

  return (
    <>
      <Show when={buffer.missing[0]()}>
        <Notice text={t("fileGone")} actions={[{ label: t("saveAgain"), run: () => void buffer.save(true) }]} />
      </Show>
      <Show when={buffer.conflict[0]()}>
        <Notice
          text={t("fileConflict")}
          actions={[
            { label: t(comparing() ? "stopComparing" : "compare"), run: () => compare(!comparing()) },
            {
              label: t("useDisk"),
              run: () => {
                setComparing(false);
                buffer.useDisk();
              },
            },
            {
              label: t("keepMine"),
              run: () => {
                setComparing(false);
                void buffer.save(true);
              },
            },
          ]}
        />
      </Show>
      <Show when={conflicted() && kind() === "text"}>
        <Notice
          text={unsolved() ? t("conflictsLeft", { n: unsolved() }) : t("conflictsSolved")}
          actions={[
            ...(unsolved()
              ? [
                  { label: t("askClaude"), run: () => askAboutConflicts(props.place.project, [path]) },
                  { label: t("takeOurs"), run: () => takeSide(true) },
                  { label: t("takeTheirs"), run: () => takeSide(false) },
                ]
              : []),
            { label: t("markSolved"), run: () => void solved(), primary: !unsolved() },
          ]}
        />
      </Show>
      <ServerOffer place={props.place} />
      <Show when={file()?.cut}>
        <Notice text={t("fileCut")} />
      </Show>
      <Show when={reviewing() && !buffer.conflict[0]() && kind() === "text"}>
        <div class="file-notice review">
          <span dir="auto">
            {buffer.review()?.new ? t("createdByClaude") : t("changedParts", { n: buffer.parts[0]() })}
          </span>
          <IconButton icon="up" label={`${t("previousChange")}${hint("previousChange")}`} onClick={() => step(goToPreviousChunk)} />
          <IconButton icon="chevron" class="down" label={`${t("nextChange")}${hint("nextChange")}`} onClick={() => step(goToNextChunk)} />
          <div class="buttons">
            <button type="button" class="primary" onClick={() => void buffer.finishReview()}>
              {t("acceptAll")}
            </button>
            <button type="button" onClick={() => void buffer.undoAll()}>
              {t("rejectAll")}
            </button>
          </div>
        </div>
      </Show>
      <div class="file-body">
        <Switch fallback={<p class="empty">{buffer.problem[0]() ?? t("loading")}</p>}>
          <Match when={kind() === "text" && rendered()}>
            <div class="rendered">
              <Markdown text={text()} />
            </div>
          </Match>
          <Match when={kind() === "text"}>
            <Text
              leaf={props.leaf.id}
              buffer={buffer}
              onCursor={(at, state) => {
                setCursor(at);
                setUnsolved(conflictCount(state));
              }}
              onView={start}
            />
          </Match>
          <Match when={kind() === "image"}>
            <div class="picture">
              <img src={file()?.text} alt={nameOf(path)} />
            </div>
          </Match>
          <Match when={kind() === "binary"}>
            <Notice
              text={t("notText")}
              actions={[{ label: t("reveal"), run: () => void attempt({ call: "revealPath", ...props.place }) }]}
            />
          </Match>
        </Switch>
      </div>
      <Show when={kind() === "text" && file()}>
        {(file) => (
          <div class="file-status">
            <span class="target" title={fullPath(props.place)}>
              {plain(folderOf(path))}
            </span>
            <Show when={found().length}>
              <button type="button" class="status-pick" title={t("problems")} onClick={() => setView("problems")}>
                <ProblemCount errors={countOf("error")} warnings={countOf("warning")} />
              </button>
            </Show>
            <span>
              {t("lineColumn", { line: cursor().line, column: cursor().column })}
              {cursor().selected ? ` ${t("selectedCount", { n: cursor().selected })}` : ""}
            </span>
            <Menu
              label={t("encoding")}
              class="status-pick"
              items={() => [
                { heading: true, label: t("saveWith") },
                ...(Object.keys(ENCODINGS) as Encoding[]).map((encoding) => ({
                  label: ENCODINGS[encoding],
                  checked: file().encoding === encoding,
                  disabled: file().readOnly,
                  run: () => void buffer.convert({ encoding }),
                })),
              ]}
            >
              {ENCODINGS[file().encoding]}
            </Menu>
            <Menu
              label={t("lineEnds")}
              class="status-pick"
              items={() =>
                [false, true].map((crlf) => ({
                  label: crlf ? "CRLF" : "LF",
                  checked: file().crlf === crlf,
                  disabled: file().readOnly,
                  run: () => void buffer.convert({ crlf }),
                }))
              }
            >
              {file().crlf ? "CRLF" : "LF"}
            </Menu>
            <ServerState place={props.place} name={languageOf(path)?.name ?? t("plainText")} />
          </div>
        )}
      </Show>
    </>
  );
}

// ----- tabs and the part below them -----

/** Takes a file out of a pane. Asks first if its changes would be lost. */
function closeFile(leaf: Leaf, path: string) {
  const id = projectOf(leaf)?.id ?? "";
  const buffer = openBuffer({ project: id, path });
  const run = () => {
    const now = pane(leaf.id);
    if (!now) return;
    const at = now.files.indexOf(path);
    const files = now.files.filter((file) => file !== path);
    const file = now.file === path ? (files[at] ?? files.at(-1) ?? null) : now.file;
    change(leaf.id, { files, file, preview: now.preview === path ? null : now.preview });
  };
  const elsewhere = panes().some(
    (other) => other.id !== leaf.id && projectOf(other)?.id === id && other.files.includes(path),
  );
  if (!buffer?.dirty[0]() || elsewhere) return run();
  setDialog({
    kind: "confirm",
    title: t("saveAsk", { name: nameOf(path) }),
    note: t("saveNote"),
    action: t("save"),
    danger: false,
    run: () => void buffer.save().then((saved) => saved && run()),
    other: {
      label: t("dontSave"),
      run: () => {
        buffer.forget();
        run();
      },
    },
  });
}

const placeOf = (leaf: Leaf, path: string): Place => ({ project: projectOf(leaf)?.id ?? "", path });
const titleOf = (path: string) => {
  const diff = readDiff(path);
  return diff ? diffTitle(diff) : nameOf(path);
};

/** The tab of an open file. The next file takes its place, unless the user keeps it. */
export function FileTab(props: { leaf: Leaf; path: string; chosen: boolean }) {
  const id = () => projectOf(props.leaf)?.id ?? "";
  const place = (path: string) => placeOf(props.leaf, path);
  const looked = () => props.leaf.preview === props.path;
  const keep = () => change(props.leaf.id, { preview: looked() ? null : props.leaf.preview });
  const compared = (path: string): MenuItem[] => [
    { label: t("closeFile"), note: keysOf("closeFile"), run: () => closeFile(props.leaf, path) },
    { label: t("closeOthers"), run: () => closeOthers(path) },
  ];
  const closeOthers = (path: string) => {
    // Unsaved ones stay, so that nothing has to be asked many times.
    const keep = props.leaf.files.filter((file) => file === path || unsaved[keyOf(place(file))]);
    change(props.leaf.id, { files: keep, file: path });
  };
  /** What changed since the last commit, for a file that Git knows. */
  const compareWithGit = (path: string) => {
    const status = gitOf(id())?.status;
    if (status) openDiff(id(), { path: status.inside + path, from: null, compare: { of: "work" } }, { keep: true });
  };
  const menu = (path: string): MenuItem[] => [
    ...(looked() ? [{ label: t("keepOpen"), run: keep }] : []),
    { label: t("showAlone"), run: () => showAlone(props.leaf.id, { tool: "code", file: path }) },
    ...(readDiff(path) ? compared(path) : fileMenu(path)),
  ];
  const fileMenu = (path: string): MenuItem[] => [
    { label: t("save"), note: keysOf("save"), run: () => void openBuffer(place(path))?.save() },
    { label: t("closeFile"), note: keysOf("closeFile"), run: () => closeFile(props.leaf, path) },
    { label: t("closeOthers"), run: () => closeOthers(path) },
    { label: t("openBeside"), run: () => openFile(place(path), { keep: true, beside: true }) },
    ...(gitOf(id())?.status
      ? [
          { label: t("openChanges"), run: () => compareWithGit(path) },
          { label: t("fileHistory"), run: () => showHistory(place(path)) },
        ]
      : []),
    { label: t("mention"), note: keysOf("mention"), run: () => mention(place(path)) },
    { label: t("copyPath"), run: () => void copyText(fullPath(place(path))) },
    { label: t("copyRelative"), run: () => void copyText(path) },
    { label: t("reveal"), run: () => void attempt({ call: "revealPath", ...place(path) }) },
  ];
  return (
    <div
      class="pane-tab file-tab"
      classList={{ chosen: props.chosen, looked: looked(), dirty: !!unsaved[keyOf(place(props.path))] }}
      onContextMenu={(event) => openMenu(event, menu(props.path))}
    >
      <button
        type="button"
        role="tab"
        aria-selected={props.chosen}
        title={readDiff(props.path)?.path ?? props.path}
        onClick={() => {
          setWantsFocus(props.leaf.id);
          chooseTab(props.leaf.id, { tool: "code", file: props.path });
        }}
        onDblClick={(event) => {
          event.stopPropagation();
          keep();
        }}
        onAuxClick={(event) => event.button === 1 && closeFile(props.leaf, props.path)}
        ref={(element) =>
          createEffect(() => props.chosen && element.scrollIntoView({ block: "nearest", inline: "nearest" }))
        }
      >
        <FileIcon path={readDiff(props.path)?.path ?? props.path} />
        <span class="strip-name">{plain(titleOf(props.path))}</span>
      </button>
      <IconButton icon="close" label={t("closeFile")} onClick={() => closeFile(props.leaf, props.path)} />
    </div>
  );
}

export default function CodePart(props: { leaf: Leaf }) {
  const id = () => projectOf(props.leaf)?.id ?? "";
  const place = (path: string) => placeOf(props.leaf, path);
  const shown = createMemo(() => (props.leaf.file && id() ? keyOf(place(props.leaf.file)) : undefined));

  const choose = (path: string | undefined) => {
    if (!path) return;
    change(props.leaf.id, { file: path });
    setWantsFocus(props.leaf.id);
    focusTool(props.leaf.id, "code");
  };
  const key = (event: KeyboardEvent) => {
    const { files, file } = props.leaf;
    const at = files.indexOf(file ?? "");
    const commands = commandsFor(chordOf(event));
    const is = (id: string, fixed: string) => commands.includes(id) || chordOf(event) === fixed;
    const step = is("nextFile", "Ctrl+PageDown") ? 1 : is("previousFile", "Ctrl+PageUp") ? -1 : 0;
    if (step) choose(files[(at + step + files.length) % files.length]);
    else if (commands.includes("closeFile") && file) closeFile(props.leaf, file);
    else return;
    event.preventDefault();
    event.stopPropagation();
  };

  return (
    <div class="part code-part" onKeyDown={key}>
        <Show when={shown()} keyed>
          {(_key) => {
            const path = props.leaf.file ?? "";
            const diff = readDiff(path);
            return diff ? (
              <DiffView leaf={props.leaf.id} project={id()} diff={diff} />
            ) : (
              <FileView leaf={props.leaf} place={place(path)} />
            );
          }}
        </Show>
    </div>
  );
}
