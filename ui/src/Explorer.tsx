// The sidebar's file tree and search, and opening files by name.
import { For, Show, createEffect, createMemo, createSignal, createUniqueId, on, onCleanup } from "solid-js";
import { createStore } from "solid-js/store";

import { setDrag } from "./Panes";
import { copyText, newTerminal, paneOf } from "./actions";
import {
  type Place,
  type Row,
  type Wanted,
  collapseAll,
  expand,
  folderOf,
  fullPath,
  isExpanded,
  isLoaded,
  join,
  keyOf,
  loadRoot,
  mention,
  nameOf,
  openFile,
  refreshFiles,
  remembered,
  renamed,
  results,
  rowsOf,
  showTreeOf,
  startSearch,
  treeProject,
  unfold,
  unsaved,
} from "./files";
import { showHistory } from "./GitView";
import { FileIcon, FolderIcon } from "./fileIcons";
import { type Mark, gitOf, marksOf, readDiff } from "./git";
import type { FoundFile } from "./generated/FoundFile";
import type { FoundLine } from "./generated/FoundLine";
import type { Leaf } from "./layout";
import { Icon, IconButton, Menu, type MenuItem, Modal, Virtual, openMenu } from "./parts";
import { attempt, focused, pane, project, projectOf, setDialog, state, toast } from "./store";
import { plain, t } from "./text";

// ----- the tree -----

/** What is being typed in the tree: a new name, or the name of something new in a folder. */
type Editing = { kind: "rename" | "file" | "folder"; path: string; /** The tree it is typed in. */ tree: string };
type TreeRow = Row & { editing?: Editing };
const [editing, setEditing] = createSignal<Editing | null>(null);
/** The chosen row of every project. */
const [chosenRows, setChosenRows] = createStore<Record<string, string | undefined>>({});
const setSelected = (project: string, path: string) => setChosenRows(project, path);

const inside = (path: string, folder: string) =>
  `${path.toLowerCase()}/`.startsWith(`${folder.toLowerCase()}/`);

/** Something unsaved would be left behind under the old name. */
const hasUnsaved = ({ project, path }: Place) =>
  Object.keys(unsaved).some((key) => {
    const [id, file = ""] = key.split("|");
    return id === project && !!unsaved[key] && inside(file, path);
  });

async function move(from: Place, to: string) {
  if (from.path === to) return;
  if (hasUnsaved(from)) return toast(t("saveFirst"), true);
  const request = { call: "renamePath", project: from.project, from: from.path, to } as const;
  if ((await attempt(request)) === undefined) return;
  renamed(from, to);
  setSelected(from.project, to);
}

async function finishEditing(id: string, name: string) {
  const what = editing();
  setEditing(null);
  if (!what || !name.trim()) return;
  if (what.kind === "rename") {
    return move({ project: id, path: what.path }, join(folderOf(what.path), name.trim()));
  }
  const path = join(what.path, name.trim().replaceAll("\\", "/"));
  const folder = what.kind === "folder";
  if ((await attempt({ call: "createPath", project: id, path, folder })) === undefined) return;
  setSelected(id, path);
  await unfold({ project: id, path });
  if (!folder) openFile({ project: id, path }, { focus: true });
}

function remove(place: Place) {
  setDialog({
    kind: "confirm",
    title: t("deleteAsk", { name: nameOf(place.path) }),
    note: t("deleteNote"),
    action: t("delete"),
    run: async () => {
      if ((await attempt({ call: "deletePath", ...place })) !== undefined) renamed(place, null);
    },
  });
}

function TreeName(props: { project: string; editing: Editing }) {
  let done = false;
  const { tree } = props.editing;
  const finish = (name: string) => {
    if (done) return;
    done = true;
    void finishEditing(props.project, name);
    document.getElementById(tree)?.focus();
  };
  const first = props.editing.kind === "rename" ? nameOf(props.editing.path) : "";
  return (
    <input
      type="text"
      dir="auto"
      value={first}
      aria-label={t("name")}
      ref={(input) =>
        requestAnimationFrame(() => {
          input.focus();
          const end = first.lastIndexOf(".");
          input.setSelectionRange(0, end > 0 ? end : first.length);
        })
      }
      onPointerDown={(event) => event.stopPropagation()}
      onDblClick={(event) => event.stopPropagation()}
      onBlur={(event) => finish(event.currentTarget.value)}
      onKeyDown={(event) => {
        event.stopPropagation();
        if (event.key === "Enter") finish(event.currentTarget.value);
        if (event.key === "Escape") finish("");
      }}
    />
  );
}

/** The files of a project: in the sidebar that of the focused pane, or of the pane that it is in. */
export function FilesView(props: { leaf?: Leaf }) {
  let box!: HTMLDivElement;
  const name = createUniqueId();
  const owner = () => (props.leaf ? projectOf(props.leaf) : treeProject());
  const id = () => owner()?.id ?? "";
  const selected = () => chosenRows[id()] ?? "";
  const within = () => (props.leaf ? { pane: props.leaf.id } : {});
  createEffect(on(id, (id) => id && !isLoaded(id) && void loadRoot(id)));

  const rows = createMemo((): TreeRow[] => {
    const list: TreeRow[] = rowsOf(id());
    const what = editing();
    if (what?.tree !== name) return list;
    const at = list.findIndex((row) => row.path === what.path);
    if (what.kind === "rename") {
      return at < 0 ? list : list.with(at, { ...list[at]!, editing: what });
    }
    const depth = at < 0 ? 0 : list[at]!.depth + 1;
    const fresh = { path: join(what.path, "\0"), name: "", folder: what.kind === "folder", depth };
    return list.toSpliced(at + 1, 0, { ...fresh, editing: what });
  });
  const current = createMemo(() => rows().findIndex((row) => row.path === selected()));
  const changed = createMemo(() => state.reviews.filter((review) => review.project === id()));
  const marks = createMemo(() => {
    const all: Map<string, Mark> = marksOf(id());
    for (const review of changed()) {
      const parts = review.path.split("/");
      const mark = (path: string, kind: Mark["kind"]) => {
        const key = keyOf({ project: id(), path });
        if (!all.has(key)) all.set(key, { kind, letter: "" });
      };
      mark(review.path, review.new ? "new" : "changed");
      for (let count = 1; count < parts.length; count++) mark(parts.slice(0, count).join("/"), "changed");
    }
    return all;
  });

  // The tree follows the file that is open in the focused pane.
  const open = createMemo(() => {
    const leaf = props.leaf ?? pane(focused());
    if (!leaf?.file || readDiff(leaf.file) || !leaf.tools.includes("code")) return undefined;
    return projectOf(leaf)?.id === id() ? leaf.file : undefined;
  });
  createEffect(
    on(open, async (path) => {
      if (!path) return;
      const project = id();
      await unfold({ project, path });
      setSelected(project, path);
    }),
  );

  /** New things go into the chosen folder, or beside the chosen file. */
  const target = (row = rows()[current()]) =>
    !row ? "" : row.folder ? row.path : folderOf(row.path);
  const create = async (kind: "file" | "folder", folder = target()) => {
    if (folder) await expand({ project: id(), path: folder }, true);
    setEditing({ kind, path: folder, tree: name });
  };
  const choose = (row: Row, how: { focus?: boolean; keep?: boolean; beside?: boolean } = {}) => {
    const place = { project: id(), path: row.path };
    setSelected(id(), row.path);
    if (row.folder) void expand(place);
    else openFile(place, { ...within(), ...how });
  };

  const menu = (row: Row | undefined): MenuItem[] => {
    const place = { project: id(), path: row?.path ?? "" };
    const folder = target(row);
    const make: MenuItem[] = [
      { label: t("newFile"), run: () => void create("file", folder) },
      { label: t("newFolder"), run: () => void create("folder", folder) },
      { label: t("terminalHere"), run: () => void newTerminal(id(), folder || null) },
    ];
    if (!row) return make;
    return [
      ...(row.folder
        ? make
        : [{ label: t("openBeside"), run: () => openFile(place, { keep: true, beside: true }) }]),
      { label: t("mention"), run: () => mention(place) },
      { label: t("copyPath"), run: () => void copyText(fullPath(place)) },
      { label: t("copyRelative"), run: () => void copyText(row.path) },
      { label: t("reveal"), run: () => void attempt({ call: "revealPath", ...place }) },
      ...(!row.folder && gitOf(id())?.status ? [{ label: t("fileHistory"), run: () => showHistory(place) }] : []),
      ...(row.folder ? [] : make),
      { label: t("rename"), note: "F2", run: () => setEditing({ kind: "rename", path: row.path, tree: name }) },
      { label: t("delete"), note: "Del", danger: true, run: () => remove(place) },
    ];
  };

  const key = (event: KeyboardEvent) => {
    if (event.ctrlKey || event.altKey) return;
    const row = rows()[current()];
    const go = (to: number) => {
      const next = rows()[Math.max(0, Math.min(rows().length - 1, to))];
      if (next) setSelected(id(), next.path);
    };
    const page = Math.max(1, Math.floor(box.clientHeight / 22) - 1);
    const place = row && { project: id(), path: row.path };
    const actions: Record<string, (() => void) | undefined> = {
      ArrowDown: () => go(current() + 1),
      ArrowUp: () => go(current() - 1),
      PageDown: () => go(current() + page),
      PageUp: () => go(current() - page),
      Home: () => go(0),
      End: () => go(rows().length - 1),
      ArrowRight: place && (() => (isExpanded(place) ? go(current() + 1) : row.folder && void expand(place, true))),
      ArrowLeft:
        place &&
        (() =>
          row.folder && isExpanded(place)
            ? void expand(place, false)
            : row.depth > 0 && setSelected(id(), folderOf(row.path))),
      Enter: row && (() => choose(row, { focus: true })),
      " ": row && (() => choose(row)),
      F2: row && (() => setEditing({ kind: "rename", path: row.path, tree: name })),
      Delete: place && (() => remove(place)),
    };
    const action = actions[event.key];
    if (!action) return;
    event.preventDefault();
    action();
  };

  /** Drags a file or folder to another folder, or into a conversation. */
  const drag = (event: PointerEvent, row: Row) => {
    if (event.button !== 0) return;
    const from = { x: event.clientX, y: event.clientY };
    const end = new AbortController();
    const place = { project: id(), path: row.path };
    let moving = false;
    let over: Element | null = null;
    const listen = { signal: end.signal };
    const mark = (element: Element | null) => {
      if (over === element) return;
      over?.classList.remove("drop-here");
      element?.classList.add("drop-here");
      over = element;
    };
    const at = (event: PointerEvent) => document.elementFromPoint(event.clientX, event.clientY);
    const stop = () => {
      end.abort();
      mark(null);
      if (!moving) return;
      const ignore = (event: Event) => event.stopPropagation();
      addEventListener("click", ignore, true);
      setTimeout(() => {
        removeEventListener("click", ignore, true);
        setDrag(null);
      });
    };
    addEventListener(
      "pointermove",
      (event) => {
        if (!moving && Math.hypot(event.clientX - from.x, event.clientY - from.y) < 6) return;
        moving = true;
        setDrag({ what: { contents: {} }, label: row.name, x: event.clientX, y: event.clientY });
        mark(at(event)?.closest(".tree-row, .tree, .chat-part, .code-part") ?? null);
      },
      listen,
    );
    addEventListener(
      "pointerup",
      (event) => {
        const on = at(event);
        stop();
        if (!moving || !on) return;
        const pane = on.closest<HTMLElement>("[data-pane]")?.dataset.pane;
        if (on.closest(".chat-part")) return mention(place);
        if (pane && !row.folder) return openFile(place, { focus: true, pane });
        if (!on.closest(".tree")) return;
        const index = on.closest<HTMLElement>(".tree-row")?.dataset.row;
        const folder = index === undefined ? "" : target(rows()[Number(index)]);
        if (inside(folder, row.path) || folder === folderOf(row.path)) return;
        setDialog({
          kind: "confirm",
          title: t("moveAsk", { name: row.name, folder: folder || (owner()?.name ?? "") }),
          note: "",
          action: t("move"),
          danger: false,
          run: () => void move(place, join(folder, row.name)),
        });
      },
      listen,
    );
    addEventListener("pointercancel", stop, listen);
    addEventListener("keydown", (event) => event.key === "Escape" && stop(), listen);
  };

  return (
    <>
      <div class="side-title">
        <Show when={!props.leaf} fallback={<span class="side-project">{t("files")}</span>}>
        <Menu
          label={t("chooseProject")}
          class="side-project"
          items={() =>
            state.projects.map((project) => ({
              label: project.name,
              checked: project.id === id(),
              run: () => showTreeOf(project.id),
            }))
          }
        >
          <span dir="auto">{owner()?.name ?? t("files")}</span>
          <Icon name="chevron" />
        </Menu>
        </Show>
        <span class="space" />
        <Show when={id()}>
          <IconButton icon="file" label={t("newFile")} onClick={() => void create("file")} />
          <IconButton icon="folder" label={t("newFolder")} onClick={() => void create("folder")} />
          <IconButton icon="refresh" label={t("refresh")} onClick={refreshFiles} />
          <IconButton icon="collapse" label={t("collapseAll")} onClick={collapseAll} />
        </Show>
      </div>
      <Show when={changed().length}>
        <div class="changed-box">
          <div class="changed-head">
            <span>{t("changedByClaude", { n: changed().length })}</span>
            <button
              type="button"
              class="link"
              onClick={() => void attempt({ call: "finishReview", project: id(), path: null })}
            >
              {t("acceptAll")}
            </button>
          </div>
          <div class="changed-list">
            <For each={changed()}>
              {(review) => (
                <button type="button" title={review.path} onClick={() => openFile(review, within())}>
                  <span class={`tree-name ${review.new ? "new" : "changed-name"}`}>{nameOf(review.path)}</span>
                  <span class="target faint">{folderOf(review.path)}</span>
                </button>
              )}
            </For>
          </div>
        </div>
      </Show>
      <Show when={id()} fallback={<p class="empty">{t("startHere")}</p>}>
        <div
          ref={box}
          id={name}
          class="tree"
          role="tree"
          tabindex="0"
          data-first
          aria-label={t("files")}
          aria-activedescendant={current() >= 0 ? `${name}-${current()}` : undefined}
          onKeyDown={key}
          onContextMenu={(event) => openMenu(event, menu(undefined))}
        >
          <Show when={isLoaded(id())} fallback={<p class="empty">{t("loading")}</p>}>
            <Virtual rows={rows()} reveal={current()}>
              {(row, index) => {
                const mark = () => marks().get(keyOf({ project: id(), path: row.path }));
                return (
                <div
                  id={`${name}-${index()}`}
                  class={`tree-row ${mark()?.kind ?? ""}`}
                  classList={{ selected: row.path === selected() }}
                  data-row={index()}
                  role="treeitem"
                  aria-level={row.depth + 1}
                  aria-selected={row.path === selected()}
                  aria-expanded={row.folder ? isExpanded({ project: id(), path: row.path }) : undefined}
                  title={row.path}
                  style={{ "padding-inline-start": `${8 + row.depth * 10}px` }}
                  onPointerDown={(event) => !row.editing && drag(event, row)}
                  onClick={(event) => !row.editing && choose(row, { beside: event.ctrlKey })}
                  onDblClick={() => !row.editing && !row.folder && choose(row, { keep: true })}
                  onContextMenu={(event) => {
                    event.stopPropagation();
                    setSelected(id(), row.path);
                    openMenu(event, menu(row));
                  }}
                >
                  <Show
                    when={row.folder}
                    fallback={
                      <>
                        <span class="tree-gap" />
                        <FileIcon path={row.name} />
                      </>
                    }
                  >
                    <Icon name="chevron" />
                    <FolderIcon name={row.name} open={isExpanded({ project: id(), path: row.path })} />
                  </Show>
                  <Show when={row.editing} fallback={<span class="tree-name">{plain(row.name)}</span>}>
                    {(editing) => <TreeName project={id()} editing={editing()} />}
                  </Show>
                  <Show when={unsaved[keyOf({ project: id(), path: row.path })]}>
                    <span class="unsaved" title={t("unsaved")} />
                  </Show>
                  <Show when={mark()?.letter}>
                    <span class="git-letter">{mark()?.letter}</span>
                  </Show>
                </div>
                );
              }}
            </Virtual>
          </Show>
        </div>
      </Show>
    </>
  );
}

// ----- searching -----

type Found =
  | { kind: "project"; project: string }
  | { kind: "file"; project: string; file: FoundFile }
  | { kind: "line"; project: string; path: string; line: FoundLine };

const [text, setText] = createSignal("");
const [options, setOptions] = createSignal({ case: false, word: false, regex: false });
const [everywhere, setEverywhere] = remembered<"all" | "one">("searchIn", "all");
const [searchProblem, setSearchProblem] = createSignal<string | null>(null);
const [folded, setFolded] = createSignal<ReadonlySet<string>>(new Set());

let searching: ReturnType<typeof setTimeout> | undefined;
function searchSoon(delay = 200) {
  clearTimeout(searching);
  searching = setTimeout(async () => {
    const one = treeProject()?.id;
    const all = state.projects.map((project) => project.id);
    // The project in front comes first.
    const projects = everywhere() === "one" ? [one] : [one, ...all.filter((id) => id !== one)];
    const wanted: Wanted = { text: text(), ...options() };
    setSearchProblem(await startSearch(projects.filter((id) => id !== undefined), wanted));
  }, delay);
}

export function SearchView() {
  const rows = createMemo(() => {
    const list: Found[] = [];
    for (const { project, files } of results.list) {
      if (everywhere() === "all" && state.projects.length > 1) list.push({ kind: "project", project });
      for (const file of files) {
        list.push({ kind: "file", project, file });
        if (folded().has(keyOf({ project, path: file.path }))) continue;
        for (const line of file.lines) list.push({ kind: "line", project, path: file.path, line });
      }
    }
    return list;
  });
  const fileCount = () => results.list.reduce((sum, { files }) => sum + files.length, 0);
  const toggle = (name: "case" | "word" | "regex", label: string, sign: string) => (
    <button
      type="button"
      class="icon-button sign"
      title={label}
      aria-label={label}
      aria-pressed={options()[name]}
      onClick={() => {
        setOptions({ ...options(), [name]: !options()[name] });
        searchSoon(0);
      }}
    >
      {sign}
    </button>
  );
  const fold = (key: string) => {
    const next = new Set(folded());
    if (!next.delete(key)) next.add(key);
    setFolded(next);
  };
  const go = (found: Extract<Found, { kind: "line" }>, keep: boolean, beside = false) => {
    const { line, column, length } = found.line;
    openFile(found, { line, column, length, keep, beside });
  };
  onCleanup(() => clearTimeout(searching));
  return (
    <>
      <div class="side-title">{t("searchFiles")}</div>
      <div class="search-box">
        <div class="search-field">
          <input
            type="text"
            dir="auto"
            data-first
            value={text()}
            placeholder={t("search")}
            aria-label={t("search")}
            onFocus={(event) => event.currentTarget.select()}
            onInput={(event) => {
              setText(event.currentTarget.value);
              searchSoon();
            }}
            onKeyDown={(event) => event.key === "Enter" && searchSoon(0)}
          />
          {toggle("case", t("matchCase"), "Aa")}
          {toggle("word", t("wholeWord"), "ab")}
          {toggle("regex", t("pattern"), ".*")}
        </div>
        <div class="search-where">
          <button
            type="button"
            class="link"
            onClick={() => {
              setEverywhere(everywhere() === "all" ? "one" : "all");
              searchSoon(0);
            }}
          >
            {everywhere() === "all" ? t("inAllProjects") : t("inProject", { name: treeProject()?.name ?? "" })}
          </button>
        </div>
        <Show when={searchProblem()}>
          <p class="search-problem" dir="auto">
            {searchProblem()}
          </p>
        </Show>
        <Show when={text() && !searchProblem()}>
          <p class="faint" role="status">
            {results.running
              ? t("searching")
              : results.lines
                ? t("foundCount", { n: results.lines, files: fileCount() })
                : t("noResults")}
            {!results.running && !results.complete ? ` ${t("foundMore")}` : ""}
          </p>
        </Show>
      </div>
      <div class="search-results">
        <Virtual rows={rows()}>
          {(row) =>
            row.kind === "project" ? (
              <div class="tree-row found-project" dir="auto">
                {project(row.project)?.name}
              </div>
            ) : row.kind === "file" ? (
              <button
                type="button"
                class="tree-row"
                title={row.file.path}
                aria-expanded={!folded().has(keyOf({ project: row.project, path: row.file.path }))}
                onClick={() => fold(keyOf({ project: row.project, path: row.file.path }))}
              >
                <Icon name="chevron" />
                <span class="tree-name">{nameOf(row.file.path)}</span>
                <span class="target faint">{folderOf(row.file.path)}</span>
                <span class="badge quiet">
                  {row.file.lines.length}
                  {row.file.more ? "+" : ""}
                </span>
              </button>
            ) : (
              <button
                type="button"
                class="tree-row found-line"
                title={`${row.path}:${row.line.line}`}
                onClick={(event) => go(row, false, event.ctrlKey)}
                onDblClick={() => go(row, true)}
              >
                <span class="target" dir="ltr">
                  {plain(row.line.before.trimStart())}
                  <mark>{plain(row.line.text)}</mark>
                  {plain(row.line.after)}
                </span>
              </button>
            )
          }
        </Virtual>
      </div>
    </>
  );
}

// ----- opening by name -----

/** Ctrl+P. With `:12` at the end it goes to that line. */
export function OpenFile(props: { onDone: () => void }) {
  const here = projectOf(pane(focused()))?.id ?? treeProject()?.id;
  const [wanted, setWanted] = createSignal("");
  const [found, setFound] = createSignal<string[]>([]);
  const [chosen, setChosen] = createSignal(0);
  let list!: HTMLDivElement;
  let asking = 0;
  const parts = () => /^(.*?)(?::(\d*))?$/.exec(wanted().trim());
  const recent = () => paneOf(here ?? "")?.files.filter((file) => !readDiff(file)).toReversed() ?? [];
  createEffect(
    on(
      () => parts()?.[1] ?? "",
      async (text) => {
        const mine = ++asking;
        setChosen(0);
        if (!here) return;
        if (!text && recent().length) return setFound(recent());
        const names = await attempt<string[]>({ call: "findFiles", project: here, text });
        // A folder cannot be opened here.
        if (mine === asking) setFound((names ?? []).filter((name) => !name.endsWith("/")));
      },
    ),
  );
  const run = (path: string | undefined, beside: boolean) => {
    if (!path || !here) return;
    props.onDone();
    const line = Number(parts()?.[2]) || undefined;
    openFile({ project: here, path }, { focus: true, beside, line });
  };
  return (
    <Modal label={t("openByName")} class="picker" onClose={props.onDone}>
      <input
        type="text"
        dir="auto"
        autofocus
        placeholder={t("openByNameHint", { name: project(here)?.name ?? "" })}
        aria-label={t("openByName")}
        onInput={(event) => setWanted(event.currentTarget.value)}
        onKeyDown={(event) => {
          const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
          if (step && found().length) {
            event.preventDefault();
            setChosen((chosen() + step + found().length) % found().length);
            list.children[chosen()]?.scrollIntoView({ block: "nearest" });
          } else if (event.key === "Enter") {
            event.preventDefault();
            run(found()[chosen()], event.ctrlKey);
          }
        }}
      />
      <div ref={list} class="picker-list" role="listbox">
        <For each={found()} fallback={<p class="empty">{t("noResults")}</p>}>
          {(path, index) => (
            <button
              type="button"
              role="option"
              tabindex="-1"
              aria-selected={index() === chosen()}
              onClick={(event) => run(path, event.ctrlKey)}
            >
              <span>{nameOf(path)}</span>
              <span class="target faint" dir="auto">
                {folderOf(path)}
              </span>
            </button>
          )}
        </For>
      </div>
    </Modal>
  );
}
