// The sidebar's version control view and its dialogs.
import { openUrl } from "@tauri-apps/plugin-opener";
import { For, Match, Show, Switch, createEffect, createMemo, createSignal, on } from "solid-js";
import { createStore } from "solid-js/store";

import { copyText } from "./actions";
import { folderOf, nameOf, openFile, remembered, showTreeOf, treeProject } from "./files";
import type { GitBranch } from "./generated/GitBranch";
import type { GitCommit } from "./generated/GitCommit";
import type { GitDetails } from "./generated/GitDetails";
import type { GitFile } from "./generated/GitFile";
import type { GitStash } from "./generated/GitStash";
import type { GitStatus } from "./generated/GitStatus";
import type { PullRequest } from "./generated/PullRequest";
import type { PullRequests } from "./generated/PullRequests";
import {
  askAboutConflicts,
  discard,
  doGit,
  doingText,
  gitOf,
  historyOf,
  markOf,
  markSolved,
  openDiff,
  ownPath,
  refreshGit,
  setHistoryOf,
} from "./git";
import { Icon, IconButton, Menu, type MenuItem, Modal, Picker, Virtual, openMenu } from "./parts";
import { attempt, setDialog, state, toast } from "./store";
import { type Key, language, plain, t } from "./text";

/** Messages that are being written, by project. */
const [messages, setMessages] = createStore<Record<string, string | undefined>>({});

function ago(seconds: number): string {
  const passed = Date.now() / 1000 - seconds;
  const format = new Intl.RelativeTimeFormat(language(), { style: "narrow", numeric: "auto" });
  if (passed < 3600) return format.format(-Math.floor(passed / 60), "minute");
  if (passed < 86_400) return format.format(-Math.floor(passed / 3600), "hour");
  if (passed < 30 * 86_400) return format.format(-Math.floor(passed / 86_400), "day");
  return new Intl.DateTimeFormat(language(), { dateStyle: "medium" }).format(seconds * 1000);
}

// ----- the list -----

type List = "conflict" | "staged" | "work";
// "graph" was "history" while that part started folded. The new name makes it start open for everyone.
type Part = List | "graph" | "stashes" | "pulls";
type Row =
  | { kind: "head"; part: Part; label: string; count?: number }
  | { kind: "file"; list: List; file: GitFile }
  | { kind: "commit"; commit: GitCommit; graph: Graph }
  | { kind: "changed"; commit: string; file: GitFile; lanes: Lanes }
  | { kind: "stash"; stash: GitStash }
  | { kind: "pull"; pull: PullRequest }
  | { kind: "more" }
  | { kind: "note"; text: string };

const [folded, setFolded] = remembered<string>("gitFolded", "stashes pulls");
const isOpen = (part: Part) => !folded().split(" ").includes(part);
const fold = (part: Part, open = !isOpen(part)) => {
  const rest = folded().split(" ").filter((other) => other && other !== part);
  setFolded((open ? rest : [...rest, part]).join(" "));
};

const isStaged = (file: GitFile) => file.staged !== null;
const isChanged = (file: GitFile) => file.changed !== null && !file.conflict;
const filesOf = (status: GitStatus, list: List) =>
  status.files.filter(list === "conflict" ? (file) => file.conflict : list === "staged" ? isStaged : isChanged);

const PAGE = 100;

/** How much of the height the changes take, in percent. The history gets the rest. */
const [share, setShare] = remembered<string>("gitShare", "50");
const HALF = "50";

// ----- the graph beside the commits -----

/** For each lane, from left to right, the commit that its line leads down to. */
type Lanes = readonly (string | null)[];
type Graph = { id: string; column: number; above: Lanes; below: Lanes; merged: number[] };

/** Gives each commit a lane. A commit continues the lane of its first child; other parents open lanes of their own. */
function graphOf(commits: GitCommit[]): Graph[] {
  let lanes: (string | null)[] = [];
  return commits.map(({ id, parents }) => {
    const above = lanes;
    const free = (list: Lanes) => {
      const at = list.indexOf(null);
      return at < 0 ? list.length : at;
    };
    const known = above.indexOf(id);
    const column = known < 0 ? free(above) : known;
    const below = above.map((to) => (to === id ? null : to));
    below[column] = parents[0] ?? null;
    const merged = parents.slice(1).map((parent) => {
      const own = below.indexOf(parent);
      const at = own < 0 ? free(below) : own;
      below[at] = parent;
      return at;
    });
    while (below.length && below.at(-1) === null) below.pop();
    lanes = below;
    return { id, column, above, below, merged };
  });
}

const STEP = 11;
/** More lanes than this are cut off, so that the subjects stay readable. */
const LANES = 6;
const laneX = (lane: number) => 8 + lane * STEP;
const widthOf = (lanes: number) => laneX(Math.min(LANES, Math.max(1, lanes)) - 1) + 8;
const lineClass = (lane: number) => `lane-${lane % 5}`;

function GraphCell(props: { graph: Graph; here: boolean }) {
  const { id, column, above, below, merged } = props.graph;
  const bend = (from: number, top: number, to: number, bottom: number) => {
    const middle = (top + bottom) / 2;
    return `M${laneX(from)} ${top}C${laneX(from)} ${middle} ${laneX(to)} ${middle} ${laneX(to)} ${bottom}`;
  };
  return (
    <svg class="git-graph" width={widthOf(Math.max(above.length, below.length, column + 1))} height="22" aria-hidden="true">
      <For each={above}>
        {(to, lane) => (
          <Show when={to !== null}>
            <path class={lineClass(lane())} d={to === id ? bend(lane(), 0, column, 11) : `M${laneX(lane())} 0V22`} />
          </Show>
        )}
      </For>
      <Show when={below[column] != null}>
        <path class={lineClass(column)} d={`M${laneX(column)} 11V22`} />
      </Show>
      <For each={merged}>{(lane) => <path class={lineClass(lane)} d={bend(column, 11, lane, 22)} />}</For>
      <circle class={lineClass(column)} classList={{ here: props.here }} cx={laneX(column)} cy="11" r="4" />
    </svg>
  );
}

/** The lines go on past the files of an open commit. */
function GraphLines(props: { lanes: Lanes }) {
  return (
    <svg class="git-graph" width={widthOf(props.lanes.length)} height="22" aria-hidden="true">
      <For each={props.lanes}>
        {(to, lane) => (
          <Show when={to !== null}>
            <path class={lineClass(lane())} d={`M${laneX(lane())} 0V22`} />
          </Show>
        )}
      </For>
    </svg>
  );
}

/** History, stashes and pull requests, read only while their part is open. */
function createExtras(id: () => string, status: () => GitStatus | null | undefined) {
  const [commits, setCommits] = createSignal<GitCommit[]>();
  const [more, setMore] = createSignal(false);
  const [details, setDetails] = createSignal<ReadonlyMap<string, GitDetails>>(new Map());
  const [stashes, setStashes] = createSignal<GitStash[]>();
  const [pulls, setPulls] = createSignal<PullRequests>();

  const file = () => {
    const wanted = historyOf();
    return wanted?.project === id() ? wanted.path : undefined;
  };
  const load = async (skip: number) => {
    const project = id();
    const own = file();
    const path = own === undefined ? null : (status()?.inside ?? "") + own;
    const page = await attempt<GitCommit[]>({ call: "gitHistory", project, skip, path });
    if (!page || project !== id() || own !== file()) return;
    setCommits(skip ? [...(commits() ?? []), ...page] : page);
    setMore(page.length === PAGE);
  };
  // Another commit, branch or server state changes what the history shows.
  const place = createMemo(() => {
    const now = status();
    return now ? [now.commit, now.branch, now.ahead, now.behind, now.upstream].join() : undefined;
  });
  createEffect(
    on([id, file], () => {
      setCommits(undefined);
      setDetails(new Map());
    }),
  );
  createEffect(
    on([id, file, place, () => isOpen("graph")], () => {
      if (place() !== undefined && isOpen("graph")) void load(0);
    }),
  );
  createEffect(
    on([id, () => status()?.stashes, () => isOpen("stashes")], async () => {
      const project = id();
      if (!status()?.stashes) return setStashes([]);
      if (!isOpen("stashes")) return;
      const list = await attempt<GitStash[]>({ call: "gitStashes", project });
      if (project === id()) setStashes(list ?? []);
    }),
  );
  const loadPulls = async () => {
    const project = id();
    setPulls(undefined);
    const found = await attempt<PullRequests>({ call: "pullRequests", project });
    if (found && project === id()) setPulls(found);
  };
  createEffect(
    on([id, () => !!status()?.remote && isOpen("pulls")], ([, wanted]) => void (wanted && loadPulls())),
  );

  const toggle = async (commit: GitCommit) => {
    const next = new Map(details());
    if (next.delete(commit.id)) return setDetails(next);
    const found = await attempt<GitDetails>({ call: "gitDetails", project: id(), id: commit.id });
    if (found) setDetails(new Map(details()).set(commit.id, found));
  };
  return { commits, more, loadMore: () => load(commits()?.length ?? 0), details, toggle, stashes, pulls, loadPulls, file };
}

export function GitView() {
  const id = () => treeProject()?.id ?? "";
  const known = () => gitOf(id());
  const status = () => known()?.status;
  const extras = createExtras(id, status);
  const act = (what: Parameters<typeof doGit>[1]) => void doGit(id(), what);

  const rows = createMemo((): Row[] => {
    const now = status();
    if (!now) return [];
    const list: Row[] = [];
    const part = (part: Part, label: string, count?: number) => {
      list.push({ kind: "head", part, label, count });
      return isOpen(part);
    };
    for (const [which, label] of [["conflict", "conflicts"], ["staged", "stagedChanges"], ["work", "changes"]] as const) {
      const files = filesOf(now, which);
      if (!files.length && (which !== "work" || now.files.length)) continue;
      if (!part(which, t(label), files.length)) continue;
      for (const file of files) list.push({ kind: "file", list: which, file });
      if (!now.files.length) list.push({ kind: "note", text: t("noChanges") });
    }
    if (now.more) list.push({ kind: "note", text: t("moreChanges") });
    if (now.stashes && part("stashes", t("stashes"), now.stashes)) {
      for (const stash of extras.stashes() ?? []) list.push({ kind: "stash", stash });
    }
    if (now.remote && part("pulls", t("pullRequests"), extras.pulls()?.list.length)) {
      const pulls = extras.pulls();
      if (!pulls) list.push({ kind: "note", text: t("loading") });
      else if (pulls.problem) list.push({ kind: "note", text: pulls.problem });
      else if (!pulls.list.length) list.push({ kind: "note", text: t("noPullRequests") });
      for (const pull of pulls?.list ?? []) list.push({ kind: "pull", pull });
    }
    return list;
  });

  // The history of one file leaves commits out, so its lines would lead nowhere.
  const graphs = createMemo(() => {
    const commits = extras.commits() ?? [];
    return graphOf(extras.file() === undefined ? commits : commits.map((commit) => ({ ...commit, parents: [] })));
  });
  const history = createMemo((): Row[] => {
    if (!isOpen("graph")) return [];
    const commits = extras.commits();
    if (!commits) return [{ kind: "note", text: t("loading") }];
    if (!commits.length) return [{ kind: "note", text: t("noCommits") }];
    const list: Row[] = [];
    commits.forEach((commit, index) => {
      const graph = graphs()[index];
      if (!graph) return;
      list.push({ kind: "commit", commit, graph });
      for (const file of extras.details().get(commit.id)?.files ?? []) {
        list.push({ kind: "changed", commit: commit.id, file, lanes: graph.below });
      }
    });
    if (extras.more()) list.push({ kind: "more" });
    return list;
  });
  const historyHead = (): Row => {
    const file = extras.file();
    return { kind: "head", part: "graph", label: file ? t("historyOf", { name: nameOf(file) }) : t("history") };
  };

  let split!: HTMLDivElement;
  const pull = (event: PointerEvent & { currentTarget: HTMLElement }) => {
    const bar = event.currentTarget;
    const { top, height } = split.getBoundingClientRect();
    bar.setPointerCapture(event.pointerId);
    const move = (at: PointerEvent) =>
      setShare(String(Math.round(Math.max(15, Math.min(85, ((at.clientY - top) / height) * 100)))));
    bar.addEventListener("pointermove", move);
    bar.addEventListener("lostpointercapture", () => bar.removeEventListener("pointermove", move), { once: true });
    event.preventDefault();
  };

  /** Opens what a click on a file should show. */
  const show = (list: List, file: GitFile, how: { keep?: boolean; beside?: boolean }) => {
    const now = status();
    const own = now && ownPath(now, file.path);
    if (own && (file.conflict || (list === "work" && file.changed === "U"))) {
      return openFile({ project: id(), path: own }, how);
    }
    const compare = { of: list === "staged" ? "staged" : "work" } as const;
    openDiff(id(), { path: file.path, from: list === "staged" ? file.from : null, compare }, how);
  };
  const stage = (files: GitFile[]) => act({ git: "stage", paths: files.map((file) => file.path) });
  const unstage = (files: GitFile[]) => {
    // The old name of a renamed file is staged too.
    const paths = files.flatMap((file) => (file.from ? [file.path, file.from] : [file.path]));
    act({ git: "unstage", paths });
  };
  const side = (files: GitFile[], ours: boolean) =>
    act({ git: "takeSide", paths: files.map((file) => file.path), ours });

  const fileMenu = (list: List, file: GitFile): MenuItem[] => {
    const now = status();
    const own = now && ownPath(now, file.path);
    const place = own === undefined || own === null ? undefined : { project: id(), path: own };
    return [
      ...(list === "conflict"
        ? [
            { label: t("takeOurs"), run: () => side([file], true) },
            { label: t("takeTheirs"), run: () => side([file], false) },
            { label: t("markSolved"), run: () => void markSolved(id(), [file.path]) },
            ...(own ? [{ label: t("askClaude"), run: () => askAboutConflicts(id(), [own]) }] : []),
          ]
        : list === "staged"
          ? [{ label: t("unstage"), run: () => unstage([file]) }]
          : [
              { label: t("stage"), run: () => stage([file]) },
              { label: t("discard"), danger: true, run: () => discard(id(), [file]) },
            ]),
      { label: t("openBeside"), run: () => show(list, file, { keep: true, beside: true }) },
      ...(place && file.changed !== "D"
        ? [{ label: t("openFile"), run: () => openFile(place, { focus: true }) }]
        : []),
      ...(place ? [{ label: t("fileHistory"), run: () => showHistory(place) }] : []),
      { label: t("copyRelative"), run: () => void copyText(own ?? file.path) },
    ];
  };
  const commitMenu = (commit: GitCommit): MenuItem[] => [
    { label: t("copyCommitId"), run: () => void copyText(commit.id) },
    { label: t("copyMessage"), run: () => void copyText(extras.details().get(commit.id)?.message ?? commit.subject) },
    {
      label: t("cherryPick"),
      run: () =>
        setDialog({
          kind: "confirm",
          title: t("cherryPickAsk", { name: commit.subject }),
          note: t("cherryPickNote"),
          action: t("cherryPick"),
          danger: false,
          run: () => act({ git: "cherryPick", id: commit.id }),
        }),
    },
    {
      label: t("revertCommit"),
      run: () =>
        setDialog({
          kind: "confirm",
          title: t("revertAsk", { name: commit.subject }),
          note: t("revertNote"),
          action: t("revertCommit"),
          danger: false,
          run: () => act({ git: "revertCommit", id: commit.id }),
        }),
    },
  ];
  const dropStash = (stash: GitStash) =>
    setDialog({
      kind: "confirm",
      title: t("dropStashAsk", { name: stash.text }),
      note: t("dropStashNote"),
      action: t("delete"),
      run: () => act({ git: "dropStash", index: stash.index }),
    });
  const stashMenu = (stash: GitStash): MenuItem[] => [
    { label: t("popStash"), run: () => act({ git: "applyStash", index: stash.index, drop: true }) },
    { label: t("applyStash"), run: () => act({ git: "applyStash", index: stash.index, drop: false }) },
    { label: t("delete"), danger: true, run: () => dropStash(stash) },
  ];
  const pullMenu = (pull: PullRequest): MenuItem[] => [
    { label: t("openInBrowser"), run: () => void openUrl(pull.url) },
    { label: t("checkOut"), run: () => act({ git: "checkOutPullRequest", number: pull.number }) },
    { label: t("copyAddress"), run: () => void copyText(pull.url) },
  ];

  const File = (props: { file: GitFile; letter: string; class: string }) => (
    <>
      <span class={`tree-name ${props.class}`} classList={{ gone: props.letter === "D" }}>
        {plain(nameOf(props.file.path))}
      </span>
      <span class="target faint">{plain(folderOf(props.file.path))}</span>
      <span class={`git-letter ${props.class}`}>{props.letter}</span>
    </>
  );
  const HeadButtons = (props: { part: Part }) => {
    const files = () => {
      const now = status();
      return now && ["conflict", "staged", "work"].includes(props.part) ? filesOf(now, props.part as List) : [];
    };
    return (
      <Switch>
        <Match when={props.part === "conflict"}>
          <IconButton
            icon="chat"
            label={t("askClaude")}
            onClick={() => {
              const now = status();
              askAboutConflicts(id(), files().flatMap((file) => (now && ownPath(now, file.path)) || []));
            }}
          />
        </Match>
        <Match when={props.part === "staged"}>
          <IconButton icon="minus" label={t("unstageAll")} onClick={() => unstage(files())} />
        </Match>
        <Match when={props.part === "work" && files().length}>
          <IconButton icon="undo" label={t("discardAll")} onClick={() => discard(id(), files())} />
          <IconButton icon="plus" label={t("stageAll")} onClick={() => stage(files())} />
        </Match>
        <Match when={props.part === "graph" && extras.file()}>
          <IconButton icon="close" label={t("wholeHistory")} onClick={() => setHistoryOf(null)} />
        </Match>
        <Match when={props.part === "pulls"}>
          <IconButton icon="refresh" label={t("refresh")} onClick={() => void extras.loadPulls()} />
          <IconButton
            icon="plus"
            label={t("newPullRequest")}
            onClick={() => setDialog({ kind: "pullRequest", project: id() })}
          />
        </Match>
      </Switch>
    );
  };

  const draw = (row: Row) => {
    switch (row.kind) {
      case "head":
        return (
          <div class="tree-row git-row git-head" aria-expanded={isOpen(row.part)}>
            <button type="button" aria-expanded={isOpen(row.part)} onClick={() => fold(row.part)}>
              <Icon name="chevron" />
              <span class="target">{row.label}</span>
            </button>
            <HeadButtons part={row.part} />
            <Show when={row.count}>
              <span class="badge quiet">{row.count}</span>
            </Show>
          </div>
        );
      case "file": {
        const { list, file } = row;
        const letter = list === "staged" ? (file.staged ?? "") : markOf(file).letter;
        const kind = list === "conflict" ? "conflict" : "UA".includes(letter) ? "new" : "changed-name";
        return (
          <div class="tree-row git-row" title={file.from ? `${file.from} → ${file.path}` : file.path} onContextMenu={(event) => openMenu(event, fileMenu(list, file))}>
            <button
              type="button"
              onClick={(event) => show(list, file, { beside: event.ctrlKey })}
              onDblClick={() => show(list, file, { keep: true })}
            >
              <File file={file} letter={letter} class={kind} />
            </button>
            <div class="row-actions">
              <Show
                when={list === "staged"}
                fallback={
                  <>
                    <Show when={list === "work"}>
                      <IconButton icon="undo" label={t("discard")} onClick={() => discard(id(), [file])} />
                    </Show>
                    <IconButton
                      icon="plus"
                      label={t(list === "conflict" ? "markSolved" : "stage")}
                      onClick={() => (list === "conflict" ? void markSolved(id(), [file.path]) : stage([file]))}
                    />
                  </>
                }
              >
                <IconButton icon="minus" label={t("unstage")} onClick={() => unstage([file])} />
              </Show>
            </div>
          </div>
        );
      }
      case "commit": {
        const { commit } = row;
        const open = () => extras.details().has(commit.id);
        const about = () =>
          [extras.details().get(commit.id)?.message ?? commit.subject, "", commit.author, new Date(commit.time * 1000).toLocaleString(), ...commit.refs, commit.id].join("\n");
        return (
          <div class="tree-row git-row" title={plain(about())} aria-expanded={open()} onContextMenu={(event) => openMenu(event, commitMenu(commit))}>
            <button type="button" aria-expanded={open()} onClick={() => void extras.toggle(commit)}>
              <GraphCell graph={row.graph} here={status()?.commit === commit.id} />
              <span class="tree-name git-subject" dir="auto">
                {plain(commit.subject)}
              </span>
              <span class="git-author faint">{plain(commit.author)}</span>
              <For each={commit.refs.slice(0, 3)}>
                {(name) => <span class="git-ref">{plain(name.replace("HEAD -> ", "").replace("tag: ", ""))}</span>}
              </For>
              <span class="space" />
              <span class="faint">{ago(commit.time)}</span>
            </button>
          </div>
        );
      }
      case "changed": {
        const { file, commit } = row;
        const letter = file.staged ?? "";
        const open = (how: { keep?: boolean; beside?: boolean }) =>
          openDiff(id(), { path: file.path, from: file.from, compare: { of: "commit", id: commit } }, how);
        return (
          <div class="tree-row git-row git-inner" title={file.path}>
            <button type="button" onClick={(event) => open({ beside: event.ctrlKey })} onDblClick={() => open({ keep: true })}>
              <GraphLines lanes={row.lanes} />
              <File file={file} letter={letter} class={letter === "A" ? "new" : "changed-name"} />
            </button>
          </div>
        );
      }
      case "stash":
        return (
          <div class="tree-row git-row" title={plain(row.stash.text)} onContextMenu={(event) => openMenu(event, stashMenu(row.stash))}>
            <button type="button" onClick={(event) => openMenu(event, stashMenu(row.stash))}>
              <span class="target" dir="auto">
                {plain(row.stash.text)}
              </span>
              <span class="faint">{ago(row.stash.time)}</span>
            </button>
            <div class="row-actions">
              <IconButton
                icon="end"
                label={t("popStash")}
                onClick={() => act({ git: "applyStash", index: row.stash.index, drop: true })}
              />
            </div>
          </div>
        );
      case "pull": {
        const { pull } = row;
        const state = (): Key | undefined =>
          pull.draft ? "draft" : pull.passed === false ? "checksFailed" : pull.approved === false ? "changesWanted" : pull.approved ? "approved" : undefined;
        return (
          <div class="tree-row git-row" title={plain(`#${pull.number} ${pull.title}\n${pull.author}, ${pull.branch}`)} onContextMenu={(event) => openMenu(event, pullMenu(pull))}>
            <button type="button" onClick={(event) => openMenu(event, pullMenu(pull))}>
              <span class="faint">#{pull.number}</span>
              <span class="target" dir="auto">
                {plain(pull.title)}
              </span>
              <Show when={state()}>
                {(state) => <span class="git-ref">{t(state())}</span>}
              </Show>
            </button>
          </div>
        );
      }
      case "more":
        return (
          <div class="tree-row git-row">
            <button type="button" onClick={() => void extras.loadMore()}>
              <span class="link">{t("showMore")}</span>
            </button>
          </div>
        );
      case "note":
        return (
          <div class="tree-row faint git-note" dir="auto" title={row.text}>
            <span class="target">{plain(row.text)}</span>
          </div>
        );
    }
  };

  const more = (now: GitStatus): MenuItem[] => [
    { label: t("fetch"), disabled: !now.remote, run: () => act({ git: "fetch" }) },
    { label: t("pull"), disabled: !now.upstream, run: () => act({ git: "pull" }) },
    { label: t("push"), disabled: !now.remote, run: () => act({ git: "push" }) },
    { heading: true, label: t("branches") },
    { label: t("switchBranch"), run: () => setDialog({ kind: "branches", project: id(), what: "switch" }) },
    { label: t("newBranch"), run: () => askBranch(id()) },
    { label: t("mergeBranch"), run: () => setDialog({ kind: "branches", project: id(), what: "merge" }) },
    { label: t("deleteBranch"), run: () => setDialog({ kind: "branches", project: id(), what: "delete" }) },
    { heading: true, label: t("other") },
    {
      label: t("stashChanges"),
      disabled: !now.files.length,
      run: () =>
        setDialog({
          kind: "text",
          title: t("stashChanges"),
          note: t("stashNote"),
          action: t("stash"),
          optional: true,
          run: (message) => act({ git: "stash", message }),
        }),
    },
    {
      label: t("newPullRequest"),
      disabled: !now.remote,
      run: () => setDialog({ kind: "pullRequest", project: id() }),
    },
  ];

  return (
    <>
      <div class="side-title">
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
          <span dir="auto">{treeProject()?.name ?? t("sourceControl")}</span>
          <Icon name="chevron" />
        </Menu>
        <span class="space" />
        <Show when={status()}>
          {(now) => (
            <>
              <IconButton icon="refresh" label={t("refresh")} onClick={() => refreshGit(id())} />
              <Menu label={t("more")} items={() => more(now())}>
                <Icon name="more" />
              </Menu>
            </>
          )}
        </Show>
      </div>
      <Show when={known()?.busy}>
        <div class="git-busy" role="progressbar" aria-label={t("working")} />
      </Show>
      <Switch fallback={<p class="empty">{id() ? t("loading") : t("startHere")}</p>}>
        <Match when={treeProject() && !treeProject()?.trusted}>
          <button type="button" class="untrusted" onClick={() => setDialog({ kind: "trust", project: id() })}>
            {t("untrusted")}
          </button>
        </Match>
        <Match when={known()?.problem}>
          <p class="empty error" dir="auto">
            {known()?.problem}
          </p>
        </Match>
        <Match when={status() === null}>
          <div class="git-none">
            <p>{t("noRepository")}</p>
            <button type="button" class="primary" data-first onClick={() => act({ git: "init" })}>
              {t("initRepository")}
            </button>
          </div>
        </Match>
        <Match when={status()}>
          {(now) => (
            <div class="git-split" ref={split}>
              <div class="git-changes" style={{ "flex-grow": isOpen("graph") ? share() : 1 }}>
                <CommitBox project={id()} status={now()} />
                <div class="git-list">
                  <Virtual rows={rows()}>{draw}</Virtual>
                </div>
              </div>
              <div
                class="git-history"
                classList={{ folded: !isOpen("graph") }}
                style={{ "flex-grow": isOpen("graph") ? 100 - Number(share()) : 0 }}
              >
                <Show when={isOpen("graph")}>
                  <div
                    class="git-sash"
                    role="separator"
                    aria-orientation="horizontal"
                    aria-label={t("resizeHistory")}
                    onPointerDown={pull}
                    onDblClick={() => setShare(HALF)}
                  />
                </Show>
                {draw(historyHead())}
                <div class="git-list">
                  <Virtual rows={history()}>{draw}</Virtual>
                </div>
              </div>
            </div>
          )}
        </Match>
      </Switch>
    </>
  );
}

// ----- what is above the list -----

function Sync(props: { project: string; status: GitStatus }) {
  const run = async () => {
    const { ahead, behind, upstream } = props.status;
    if (upstream && behind && (await doGit(props.project, { git: "pull" })) === undefined) return;
    if (!upstream || ahead) await doGit(props.project, { git: "push" });
    else if (!behind) await doGit(props.project, { git: "fetch" });
  };
  const label = () => {
    const { ahead, behind, upstream } = props.status;
    if (!upstream) return t("publishBranch");
    if (ahead && behind) return t("pullAndPush");
    return behind ? t("pull") : ahead ? t("push") : t("fetch");
  };
  return (
    <button type="button" class="git-sync" title={label()} aria-label={label()} onClick={() => void run()}>
      <Show when={props.status.upstream} fallback={<Icon name="send" />}>
        <Icon name="sync" />
        <Show when={props.status.behind || props.status.ahead}>
          <span dir="ltr">
            {props.status.behind}↓ {props.status.ahead}↑
          </span>
        </Show>
      </Show>
    </button>
  );
}

function CommitBox(props: { project: string; status: GitStatus }) {
  const message = () => messages[props.project] ?? "";
  const [asking, setAsking] = createSignal(false);
  const staged = () => props.status.files.some(isStaged);
  const conflicts = () => props.status.files.some((file) => file.conflict);
  const busy = () => !!gitOf(props.project)?.busy;

  const commit = async (how: { amend?: boolean; push?: boolean } = {}) => {
    const { project } = props;
    const text = message();
    const amend = how.amend ?? false;
    if (!amend && !staged() && !props.status.files.length) return toast(t("nothingToCommit"));
    if (!amend && !text.trim()) return document.querySelector<HTMLElement>(".git-message")?.focus();
    // As in VS Code: without a choice, everything is meant. An amend without one changes the text.
    const all = !staged() && !amend;
    if ((await doGit(project, { git: "commit", message: text, all, amend })) === undefined) return;
    if (messages[project] === text) setMessages(project, undefined);
    if (how.push) await doGit(project, { git: "push" });
  };
  const suggest = async () => {
    const { project } = props;
    const before = messages[project];
    setAsking(true);
    const text = await attempt<string>({ call: "suggestMessage", project });
    setAsking(false);
    // What the user wrote in the meantime counts more.
    if (text && messages[project] === before) setMessages(project, text);
  };
  return (
    <div class="git-top">
      <div class="git-branch">
        <button
          type="button"
          class="target"
          title={t("switchBranch")}
          onClick={() => setDialog({ kind: "branches", project: props.project, what: "switch" })}
        >
          <Icon name="git" />
          <span class="target" dir="ltr">
            {plain(props.status.branch ?? t("noBranch", { id: props.status.commit?.slice(0, 7) ?? "" }))}
          </span>
        </button>
        <Show when={props.status.remote && props.status.branch && props.status.commit}>
          <Sync project={props.project} status={props.status} />
        </Show>
      </div>
      <Show when={doingText(props.status)}>
        {(text) => (
          <div class="git-doing" role="status">
            <span>{t(text())}</span>
            <div class="buttons">
              <button type="button" class="primary" disabled={conflicts() || busy()} title={conflicts() ? t("solveFirst") : undefined} onClick={() => void doGit(props.project, { git: "continue" })}>
                {t("continue")}
              </button>
              <button
                type="button"
                onClick={() =>
                  setDialog({
                    kind: "confirm",
                    title: t("abortAsk"),
                    note: t("abortNote"),
                    action: t("abort"),
                    run: () => void doGit(props.project, { git: "abort" }),
                  })
                }
              >
                {t("abort")}
              </button>
            </div>
          </div>
        )}
      </Show>
      <div class="git-write">
        <textarea
          class="git-message"
          dir="auto"
          data-first
          rows={Math.min(8, Math.max(2, message().split("\n").length))}
          maxlength="20000"
          placeholder={t("commitMessage")}
          aria-label={t("commitMessage")}
          value={message()}
          onInput={(event) => setMessages(props.project, event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key !== "Enter" || !event.ctrlKey) return;
            event.preventDefault();
            void commit();
          }}
        />
        <IconButton
          icon="spark"
          class={asking() ? "speaking" : ""}
          label={t("suggestMessage")}
          onClick={() => !asking() && void suggest()}
        />
      </div>
      <div class="git-commit">
        <button type="button" class="primary" disabled={busy() || conflicts()} title="Ctrl+Enter" onClick={() => void commit()}>
          {t(staged() || !props.status.files.length ? "commit" : "commitAll")}
        </button>
        <Menu
          label={t("more")}
          class="primary"
          items={() => [
            { label: t("commitPush"), disabled: !props.status.remote || conflicts(), run: () => void commit({ push: true }) },
            { label: t("amend"), note: t("amendNote"), disabled: !props.status.commit || !!props.status.doing, run: () => void commit({ amend: true }) },
          ]}
        >
          <Icon name="chevron" />
        </Menu>
      </div>
    </div>
  );
}

// ----- dialogs -----

function askBranch(id: string) {
  setDialog({
    kind: "text",
    title: t("newBranch"),
    note: t("newBranchNote"),
    action: t("create"),
    run: (name) => void doGit(id, { git: "createBranch", name: name.replace(/\s+/g, "-") }),
  });
}

export function BranchPicker(props: { project: string; what: "switch" | "merge" | "delete"; onDone: () => void }) {
  const [branches, setBranches] = createSignal<GitBranch[]>();
  void attempt<GitBranch[]>({ call: "gitBranches", project: props.project }).then((list) => setBranches(list ?? []));
  const title = { switch: "switchBranch", merge: "mergeBranch", delete: "deleteBranch" } as const;
  const choose = async ({ name }: GitBranch) => {
    const { project, what } = props;
    if (what === "switch") return void doGit(project, { git: "switch", branch: name });
    if (what === "merge") return void doGit(project, { git: "merge", branch: name });
    const remove = (force: boolean) => doGit(project, { git: "deleteBranch", name, force });
    setDialog({
      kind: "confirm",
      title: t("deleteAsk", { name }),
      note: t("deleteBranchNote"),
      action: t("delete"),
      run: () => void remove(false),
      other: { label: t("deleteAnyway"), run: () => void remove(true) },
    });
  };
  const items = () => {
    const all = branches() ?? [];
    const local = new Set(all.filter((branch) => !branch.remote).map((branch) => branch.name));
    const known = ({ name, remote }: GitBranch) => remote && local.has(name.split("/").slice(1).join("/"));
    const fits = (branch: GitBranch) =>
      props.what === "switch" ? branch.current || !known(branch) : !branch.current && (props.what === "merge" || !branch.remote);
    const list = all.filter(fits).map((branch) => ({
      label: `${branch.current ? "✓ " : ""}${plain(branch.name)}`,
      note: plain(branch.subject),
      run: () => !branch.current && void choose(branch),
    }));
    return props.what === "switch" && branches()
      ? [{ label: `+ ${t("newBranch")}`, run: () => askBranch(props.project) }, ...list]
      : list;
  };
  return (
    <Picker
      label={t(title[props.what])}
      empty={branches() ? undefined : t("loading")}
      items={items()}
      onDone={props.onDone}
    />
  );
}

export function TextDialog(props: {
  title: string;
  note: string;
  action: string;
  value?: string;
  optional?: boolean;
  run: (text: string) => void;
  onDone: () => void;
}) {
  let input!: HTMLInputElement;
  const save = (event: SubmitEvent) => {
    event.preventDefault();
    const text = input.value.trim();
    if (!text && !props.optional) return;
    props.onDone();
    props.run(text);
  };
  return (
    <Modal label={props.title} class="question" onClose={props.onDone}>
      <h2>{props.title}</h2>
      <form onSubmit={save} class="rename">
        <input
          ref={input}
          type="text"
          dir="auto"
          autofocus
          maxlength="500"
          value={props.value ?? ""}
          onFocus={() => input.select()}
          aria-label={props.title}
        />
        <p>{props.note}</p>
        <div class="buttons">
          <button type="submit" class="primary">
            {props.action}
          </button>
          <button type="button" onClick={props.onDone}>
            {t("cancel")}
          </button>
        </div>
      </form>
    </Modal>
  );
}

export function PullRequestDialog(props: { project: string; onDone: () => void }) {
  let title!: HTMLInputElement;
  let text!: HTMLTextAreaElement;
  let draft!: HTMLInputElement;
  // The last commit is a good start.
  const request = { call: "gitHistory", project: props.project, skip: 0, path: null } as const;
  void attempt<GitCommit[]>(request).then((commits) => {
    if (commits?.[0] && !title.value) title.value = commits[0].subject;
  });
  const create = async (event: SubmitEvent) => {
    event.preventDefault();
    if (!title.value.trim()) return title.focus();
    const what = { title: title.value.trim(), text: text.value, draft: draft.checked };
    props.onDone();
    const address = await doGit(props.project, { git: "createPullRequest", ...what });
    if (address?.startsWith("https://")) await openUrl(address);
  };
  return (
    <Modal label={t("newPullRequest")} class="question" onClose={props.onDone}>
      <h2>{t("newPullRequest")}</h2>
      <form onSubmit={(event) => void create(event)} class="rename">
        <input ref={title} type="text" dir="auto" autofocus maxlength="250" placeholder={t("title")} aria-label={t("title")} />
        <textarea ref={text} dir="auto" rows="8" maxlength="60000" placeholder={t("description")} aria-label={t("description")} />
        <label class="option">
          <input ref={draft} type="checkbox" />
          {t("asDraft")}
        </label>
        <p>{t("pullRequestNote", { branch: gitOf(props.project)?.status?.branch ?? "" })}</p>
        <div class="buttons">
          <button type="submit" class="primary">
            {t("create")}
          </button>
          <button type="button" onClick={props.onDone}>
            {t("cancel")}
          </button>
        </div>
      </form>
    </Modal>
  );
}

/** Set by the window: shows the version control view. */
let reveal = () => {};
export const onShowGit = (show: () => void) => {
  reveal = show;
};

/** Shows the commits that changed a file. */
export function showHistory(place: { project: string; path: string }) {
  showTreeOf(place.project);
  setHistoryOf(place);
  fold("graph", true);
  reveal();
}
