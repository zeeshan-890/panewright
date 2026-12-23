// Things the user can do, shared by buttons, menus, shortcuts and the command palette.
import { open, save } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { batch } from "solid-js";

import type { Done } from "./generated/Done";
import type { Exported } from "./generated/Exported";
import type { GitStatus } from "./generated/GitStatus";
import type { Profile } from "./generated/Profile";
import type { Session } from "./generated/Session";
import type { Topic } from "./generated/Topic";
import * as tree from "./layout";
import {
  attempt,
  focused,
  pane,
  panes,
  leave,
  leftAt,
  onState,
  project,
  projectOf,
  root,
  saveLayout,
  session,
  setApprovalsOpen,
  setDialog,
  setFocused,
  setRoot,
  setZoomed,
  state,
  toast,
  unread,
  visitProject,
  isShown,
  putInWorkspace,
  workspace,
  zoomed,
} from "./store";
import { defaultShell, openShell } from "./terminals";
import { t } from "./text";

export function focusPane(id: string, intoMessage = true) {
  if (zoomed() && zoomed() !== id) setZoomed(id);
  if (focused() !== id) {
    setFocused(id);
    saveLayout();
  }
  if (!intoMessage) return;
  requestAnimationFrame(() => {
    const box = document.querySelector(`[data-pane="${id}"]`);
    const places = [".composer textarea", ".terminal textarea", ".cm-content", "[data-first]"];
    for (const place of places) {
      const field = box?.querySelector<HTMLElement>(place);
      if (field) return field.focus();
    }
  });
}

/** Adds a pane beside another, along its longer side unless told otherwise. */
export function split(
  showing: Partial<tree.Contents>,
  edge?: tree.Edge,
  beside = focused(),
): string | undefined {
  if (panes().length >= tree.MAX_PANES) {
    toast(t("tooManyPanes"), true);
    return undefined;
  }
  const leaf = tree.newLeaf(showing);
  const target = panes().find((pane) => pane.id === beside) ?? panes()[0];
  const box = target && document.querySelector(`[data-pane="${target.id}"]`);
  const wide = !box || box.clientWidth > box.clientHeight * 1.1;
  // Two panes side by side need room to be readable.
  if (edge === "right" && box && box.clientWidth < 440) edge = "bottom";
  batch(() => {
    setRoot(tree.insert(root(), target?.id ?? "", edge ?? (wide ? "right" : "bottom"), leaf));
    setZoomed(null);
    focusPane(leaf.id);
    saveLayout();
  });
  return leaf.id;
}

/** Changes what a pane shows and remembers it. */
export function change(id: string, contents: Partial<tree.Contents>) {
  setRoot(tree.put(root(), id, contents));
  saveLayout();
}

/** Shows a part besides those that are visible. */
const withTool = (leaf: tree.Contents, tool: tree.Tool): tree.Tool[] =>
  leaf.tools.includes(tool) ? leaf.tools : [...leaf.tools, tool];

const boxOf = (id: string) => document.querySelector<HTMLElement>(`[data-pane="${id}"]`);

/** A click on a tab. Files and terminals stand at the edge if there is room, and a second click puts
 * them away. The conversation and the open file take each other's place. */
export function chooseTab(id: string, { tool, file }: tree.Tab) {
  const leaf = pane(id);
  if (!leaf) return;
  const shown = leaf.tools.includes(tool);
  const edge = tool === "tree" || tool === "terminal";
  if (edge && shown && leaf.tools.length > 1) {
    change(id, { tools: leaf.tools.filter((other) => other !== tool) });
    return focusPane(id);
  }
  const box = boxOf(id);
  const room = tool === "tree" ? (box?.clientWidth ?? 0) >= 560 : (box?.clientHeight ?? 0) >= 360;
  const docked = leaf.tools.filter((other) => other === "tree" || other === "terminal");
  // Files alone were only there to choose something.
  const rest = leaf.tools.length === 1 && (box?.clientWidth ?? 0) < 560 ? [] : docked;
  const tools = shown ? leaf.tools : edge ? (room ? [...leaf.tools, tool] : [tool]) : [...rest, tool];
  change(id, { tools, ...(file === undefined ? {} : { file }) });
  focusTool(id, tool);
}

/** Shows only this part of a pane. */
export function showAlone(id: string, { tool, file }: tree.Tab) {
  change(id, { tools: [tool], ...(file === undefined ? {} : { file }) });
  focusTool(id, tool);
}

/** Shows a part besides those that are visible, and goes to it. */
export function showTool(id: string, tool: tree.Tool) {
  const leaf = pane(id);
  if (!leaf) return;
  if (!leaf.tools.includes(tool)) change(id, { tools: withTool(leaf, tool) });
  focusTool(id, tool);
}

/** Makes a small button of the tab of a fixed part. Nothing in it ends. */
export function hideTool(id: string, tool: tree.Tool) {
  const leaf = pane(id);
  if (!leaf) return;
  const tools = leaf.tools.filter((other) => other !== tool);
  change(id, { tools, hidden: [...new Set([...leaf.hidden, tool])] });
}

export function focusTool(id: string, tool: tree.Tool | undefined) {
  focusPane(id, false);
  // Parts that load on first use take the focus themselves once they are there.
  const place = {
    tree: ".tree",
    chat: ".composer textarea",
    code: ".cm-content",
    terminal: ".terminal textarea",
  };
  requestAnimationFrame(() => {
    if (tool) boxOf(id)?.querySelector<HTMLElement>(place[tool])?.focus();
  });
}

/** Moves a tab within its pane, beside what is there, or to another pane. */
export function dropTab(from: string, key: string, to: string, edge: tree.Edge, at?: number) {
  const leaf = pane(from);
  const other = pane(to);
  const tab = leaf && tree.tabsOf(leaf).find((tab) => tree.keyOfTab(tab) === key);
  const own = projectOf(leaf)?.id;
  if (!leaf || !other || !tab || !own) return;
  const { tool, file } = tab;
  if (from === to && at !== undefined) return change(from, tree.moveTab(leaf, key, at));
  if (from === to && edge === "center") return showAlone(from, tab);
  if (from === to && file === undefined) {
    const below = edge === "bottom" || edge === "top";
    if (below) {
      // What is shown alone goes below, or the other part does.
      const rest = tree.placed(leaf).beside.filter((shown) => shown !== tool);
      const under = edge === "bottom" ? tool : rest.length === 1 ? (rest[0] ?? null) : leaf.under;
      return change(from, { under, tools: withTool(leaf, tool) });
    }
    const end = edge === "left" ? 0 : tree.tabsOf(leaf).length;
    const under = leaf.under === tool ? null : leaf.under;
    change(from, { ...tree.moveTab(leaf, key, end), under, tools: withTool(leaf, tool) });
    return focusTool(from, tool);
  }
  if (edge === "center" && projectOf(other)?.id !== own) return;
  const files = leaf.files.filter((one) => one !== file);
  const without: Partial<tree.Contents> =
    file !== undefined
      ? {
          files,
          file: leaf.file === file ? (files.at(-1) ?? null) : leaf.file,
          preview: leaf.preview === file ? null : leaf.preview,
        }
      : {
          tools: leaf.tools.filter((shown) => shown !== tool),
          hidden: [...leaf.hidden, tool],
          // Without its session, the pane still belongs to the project.
          ...(tool === "chat" ? { session: null, project: own } : {}),
          ...(tool === "terminal" ? { terminal: null } : {}),
        };
  const what: Partial<tree.Contents> =
    tool === "chat"
      ? { session: leaf.session }
      : tool === "terminal"
        ? { terminal: leaf.terminal }
        : file !== undefined
          ? { files: [file], file, preview: leaf.preview === file ? file : null }
          : {};
  batch(() => {
    if (edge === "center") {
      const all = file === undefined || other.files.includes(file) ? other.files : [...other.files, file];
      if (all.length > tree.MAX_FILES) return toast(t("tooManyTabs"), true);
      const merged = file === undefined ? what : { files: all, file };
      // Two conversations change places.
      const back = tool === "chat" && other.session ? { session: other.session } : without;
      change(from, back);
      change(to, { project: own, ...merged, tools: withTool(other, tool) });
      focusTool(to, tool);
    } else {
      const only: Partial<tree.Contents> = {
        ...what,
        project: own,
        tools: [tool],
        hidden: tree.TOOLS.filter((one) => one !== tool && one !== "code"),
      };
      if (split(only, edge, to) === undefined) return;
      change(from, without);
    }
    // A pane that only held this tab has no more use.
    const now = pane(from);
    const empty = now && !now.files.length && !now.session && ["tree", "chat", "terminal"].every((one) => now.hidden.includes(one as tree.Tool));
    if (empty && panes().length > 1) hidePane(from);
  });
}

/** Ctrl+`: shows the terminal and goes to it, or hides it. */
export function toggleTerminal() {
  const leaf = pane(focused());
  if (!leaf || !projectOf(leaf)) return toast(t("chooseProjectFirst"));
  const open = leaf.tools.includes("terminal");
  if (!open || !document.activeElement?.closest(".terminal-part")) return showTool(leaf.id, "terminal");
  change(leaf.id, { tools: leaf.tools.filter((tool) => tool !== "terminal") });
  focusPane(leaf.id);
}

/** A pane that shows this project, the focused one if possible. */
export function paneOf(projectId: string): tree.Leaf | undefined {
  const all = panes().filter((leaf) => projectOf(leaf)?.id === projectId);
  return all.find((leaf) => leaf.id === focused()) ?? all[0];
}

/** Shows a terminal in a pane of its project, or in a new one. */
export function showTerminal(projectId: string, terminal: number | null, below = paneOf(projectId)) {
  if (below) {
    change(below.id, { terminal, tools: withTool(below, "terminal") });
    focusTool(below.id, "terminal");
  } else {
    split({ project: projectId, tools: ["terminal"], hidden: ["tree", "chat"], terminal });
  }
}

/** Opens a terminal in a project, optionally in one of its folders. */
export async function newTerminal(projectId: string, folder: string | null = null) {
  if (!project(projectId)?.trusted) {
    setDialog({ kind: "trust", project: projectId });
    return;
  }
  const id = await openShell(projectId, defaultShell(), folder);
  if (id !== undefined) showTerminal(projectId, id);
}

export function closeTerminal(id: number) {
  const run = () => void attempt({ call: "closeTerminal", terminal: id });
  if (!state.terminals.find((terminal) => terminal.id === id)?.running) return run();
  setDialog({
    kind: "confirm",
    title: t("closeTerminalAsk"),
    note: t("closeTerminalNote"),
    action: t("closeTerminal"),
    run,
  });
}

export function showSession(id: string, where: "here" | "beside" = "here") {
  visitProject(session(id)?.project);
  const visible = panes().find((pane) => pane.session === id);
  if (visible) return showTool(visible.id, "chat");
  const own = session(id)?.project;
  const target = paneOf(own ?? "") ?? pane(focused());
  if (!target || where === "beside") return void split({ ...(target ? {} : leftAt(own)), session: id });
  batch(() => {
    if (projectOf(target)?.id !== own) leave(target);
    setRoot(tree.put(root(), target.id, showingSession(target, id)));
    focusPane(target.id);
    saveLayout();
  });
}

/** Every project gets back the tabs that it had. */
function showingSession(leaf: tree.Leaf, id: string): Partial<tree.Contents> {
  const own = session(id)?.project;
  const contents = projectOf(leaf)?.id === own ? leaf : { ...tree.empty(), ...leftAt(own) };
  return { ...contents, session: id, tools: withTool(contents, "chat") };
}

export function hidePane(id: string) {
  batch(() => {
    leave(pane(id));
    setRoot(tree.remove(root(), id));
    if (zoomed() === id) setZoomed(null);
    if (focused() === id) setFocused(tree.leaves(root())[0]?.id ?? null);
    saveLayout();
  });
}

export function toggleZoom(id = focused()) {
  setZoomed(zoomed() ? null : id);
  saveLayout();
}

/** Moves a pane, or shows a session, next to or inside another pane. */
export function drop(
  what: { pane?: string; contents: Partial<tree.Contents> },
  on: string,
  edge: tree.Edge,
) {
  const shown = panes().find((pane) => pane.session && pane.session === what.contents.session);
  const moving = what.pane ?? shown?.id;
  if (moving === on) return;
  batch(() => {
    if (edge === "center") {
      // Two visible panes change places.
      const other = pane(on) ?? tree.empty();
      const moved = pane(moving) ?? { ...tree.empty(), ...what.contents };
      const swapped = moving ? tree.put(root(), moving, other) : root();
      setRoot(tree.put(swapped, on, moved));
      focusPane(on);
    } else {
      const leaf = tree.newLeaf(pane(moving) ?? what.contents);
      setRoot(tree.insert(moving ? tree.remove(root(), moving) : root(), on, edge, leaf));
      focusPane(leaf.id);
    }
    saveLayout();
  });
}

/**
 * Opens a session in the chat of its project: in `pane`, else in a pane that shows the project.
 * The session that was there stays open and is found in the history.
 */
export async function newSession(projectId: string, saved: string | null = null, pane?: string) {
  if (!project(projectId)?.trusted) {
    setDialog({ kind: "trust", project: projectId });
    return;
  }
  const id = await attempt<string>({ call: "openSession", project: projectId, saved });
  if (!id) return;
  // The choice in an empty pane offers the projects of other workspaces too.
  const space = workspace();
  if (space && !isShown(projectId)) putInWorkspace(projectId, space.id, true);
  const visible = panes().find((p) => p.session === id);
  if (visible) return showTool(visible.id, "chat");
  const wanted = pane ?? focused();
  // Failing that, a pane with nothing in it.
  const free = panes().find((p) => p.id === wanted && !p.session && !p.project);
  const target =
    panes().find((p) => p.id === wanted && projectOf(p)?.id === projectId) ??
    paneOf(projectId) ??
    free ??
    panes().find((p) => !p.session && !p.project);
  if (!target) return void split({ ...leftAt(projectId), session: id, tools: ["chat"] });
  const contents = projectOf(target) ? target : { ...tree.empty(), ...leftAt(projectId) };
  batch(() => {
    setRoot(
      tree.put(root(), target.id, { ...contents, session: id, tools: withTool(contents, "chat") }),
    );
    focusPane(target.id);
    saveLayout();
  });
}

export async function addFolder(folder: string) {
  const id = await attempt<string>({ call: "addProject", folder });
  if (!id) return;
  const known = state.sessions.find((session) => session.project === id);
  if (known) showSession(known.id);
  // A new project may not have arrived here yet, but then it is not trusted either.
  else if (project(id)?.trusted) void newSession(id);
  else setDialog({ kind: "trust", project: id });
}

export async function pickFolder() {
  const folder = await open({ directory: true, title: t("addProject") });
  if (folder) await addFolder(folder);
}

export async function trust(id: string) {
  if ((await attempt({ call: "trustProject", project: id })) === undefined) return;
  const opened = await attempt<string>({ call: "openSession", project: id, saved: null });
  if (!opened) return;
  const busy = panes().some((pane) => pane.id === focused() && pane.session);
  showSession(opened, busy ? "beside" : "here");
}

function hideSessions(which: (session: Session) => boolean) {
  for (const pane of panes()) {
    const shown = session(pane.session);
    if (!shown || !which(shown)) continue;
    // What else the pane shows stays.
    const more = pane.files.length > 0 || pane.tools.some((tool) => tool !== "chat");
    if (more) change(pane.id, { session: null, project: shown.project });
    else hidePane(pane.id);
  }
}

export function removeProject(id: string) {
  setDialog({
    kind: "confirm",
    title: t("removeProjectAsk", { name: project(id)?.name ?? "" }),
    note: t("removeProjectNote"),
    action: t("remove"),
    run: () => {
      panes().forEach((leaf) => projectOf(leaf)?.id === id && hidePane(leaf.id));
      void attempt({ call: "removeProject", project: id });
    },
  });
}

/** Waits for a project that was just added to arrive here. */
async function arrived(id: string) {
  for (let tries = 0; tries < 40 && !project(id); tries++) {
    await new Promise((done) => setTimeout(done, 50));
  }
}

/** Starts a session in a copy of the repository, where it cannot change the files of others. */
export function newCopy(projectId: string) {
  const own = project(project(projectId)?.parent ?? projectId);
  if (!own) return;
  setDialog({
    kind: "text",
    title: t("newCopyOf", { name: own.name }),
    note: t("newCopyNote"),
    action: t("create"),
    run: async (text) => {
      const name = text.trim().replace(/\s+/g, "-");
      const id = await attempt<string>({ call: "addWorktree", project: own.id, name });
      if (!id) return;
      await arrived(id);
      await newSession(id);
    },
  });
}

export async function mergeCopy(id: string) {
  const copy = project(id);
  if (!copy?.parent || !copy.branch) return;
  const now = await attempt<GitStatus | null>({ call: "gitStatus", project: id });
  if (now === undefined) return;
  if (now?.files.length) return toast(t("commitCopyFirst"), true);
  const act = { git: "merge", branch: now?.branch ?? copy.branch } as const;
  if ((await attempt({ call: "git", project: copy.parent, act })) !== undefined) {
    toast(t("copyMerged", { name: copy.name, project: project(copy.parent)?.name ?? "" }));
  }
}

export async function removeCopy(id: string) {
  const name = project(id)?.name ?? "";
  const now = await attempt<GitStatus | null>({ call: "gitStatus", project: id });
  const changes = now?.files.length ?? 0;
  setDialog({
    kind: "confirm",
    title: t("removeCopyAsk", { name }),
    note: changes ? t("removeCopyLoses", { n: changes }) : t("removeCopyNote", { name }),
    action: t("delete"),
    run: () => {
      panes().forEach((leaf) => projectOf(leaf)?.id === id && hidePane(leaf.id));
      void attempt({ call: "removeWorktree", project: id, force: changes > 0 });
    },
  });
}

export function archiveSession(id: string) {
  hideSessions((session) => session.id === id);
  void attempt({ call: "archive", conversation: id, on: true });
}

export function closeSession(id: string) {
  const run = () => {
    hideSessions((session) => session.id === id);
    void attempt({ call: "closeSession", session: id });
  };
  const phase = session(id)?.phase;
  if (!phase || ["asleep", "idle", "crashed"].includes(phase)) return run();
  setDialog({
    kind: "confirm",
    title: t("closeSessionAsk"),
    note: t("closeSessionNote"),
    action: t("closeSession"),
    run,
  });
}

export function setProfile(projectId: string, profile: Profile) {
  const run = () => void attempt({ call: "setProfile", project: projectId, profile });
  if (profile !== "full") return run();
  setDialog({
    kind: "confirm",
    title: t("fullTitle", { name: project(projectId)?.name ?? "" }),
    note: t("fullWarning"),
    action: t("fullAllow"),
    run,
  });
}

export async function stopAll() {
  if ((await attempt({ call: "stopAll" })) !== undefined) toast(t("stopped"));
}

/** Goes to the session that has waited longest: questions first, then finished work. */
export function nextWaiting() {
  const first = (list: Session[]) => list.toSorted((a, b) => a.since - b.since)[0];
  const current = panes().find((pane) => pane.id === focused())?.session;
  const next =
    first(state.sessions.filter((session) => session.approvals.length > 0)) ??
    first(state.sessions.filter((session) => unread(session) && session.id !== current));
  if (!next) return toast(t("noApprovals"));
  showSession(next.id);
  if (next.approvals[0]) focusApproval(next.approvals[0].request);
}

export function focusApproval(request?: string) {
  setApprovalsOpen(true);
  // After the pane has taken the focus.
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      const cards = [...document.querySelectorAll<HTMLElement>("[data-approval]")];
      const card = cards.find((card) => card.dataset.approval === request) ?? cards[0];
      card?.focus();
      card?.scrollIntoView({ block: "nearest" });
    }),
  );
}

// ----- one session -----

export const attachable = (type: string) => /^image\/(png|jpeg|gif|webp)$/.test(type);

export const openPage = (id: string, topic: Topic) =>
  setDialog({ kind: "page", session: id, topic });

/** Puts text into the message box of a session that is on screen. */
export function composeIn(id: string, text: string) {
  toMessage(id, "compose", text);
}

/** Adds text at the cursor of the message box, after what is written there already. */
export function addToMessage(id: string, text: string) {
  toMessage(id, "insert", text);
}

function toMessage(id: string, event: "compose" | "insert", detail: string) {
  const leaf = panes().find((pane) => pane.session === id);
  if (!leaf) return;
  if (!leaf.tools.includes("chat")) change(leaf.id, { tools: withTool(leaf, "chat") });
  document
    .querySelector(`[data-pane="${leaf.id}"]`)
    ?.dispatchEvent(new CustomEvent(event, { detail }));
}

/** The session that something from a pane should go to: its own, or another of its project. */
export function sessionFor(leaf: tree.Leaf | undefined): string | undefined {
  if (leaf?.session) return leaf.session;
  const id = projectOf(leaf)?.id;
  const shown = panes().find((other) => other.session && projectOf(other)?.id === id)?.session;
  if (!shown) toast(t("noSessionHere"));
  return shown ?? undefined;
}

export function clearSession(id: string) {
  const run = () => void attempt({ call: "clear", session: id });
  if (!session(id)?.turns && !session(id)?.title) return run();
  setDialog({
    kind: "confirm",
    title: t("clearAsk"),
    note: t("clearNote"),
    action: t("clearSession"),
    danger: false,
    run,
  });
}

export async function copyText(text: string) {
  await navigator.clipboard.writeText(text);
  toast(t("copied"));
}

export async function copyConversation(id: string) {
  const exported = await attempt<Exported>({ call: "export", session: id, path: null });
  if (exported) await copyText(exported.text);
}

export async function saveConversation(id: string) {
  const name = (session(id)?.title || t("untitled")).replace(/[\\/:*?"<>|\n]+/g, " ").slice(0, 60);
  const path = await save({
    title: t("saveConversation"),
    defaultPath: `${project(session(id)?.project)?.folder ?? ""}\\${name.trim()}.txt`,
    filters: [{ name: "Text", extensions: ["txt", "md"] }],
  });
  if (!path) return;
  if ((await attempt({ call: "export", session: id, path })) !== undefined) toast(t("saved"));
}

export async function branchFrom(id: string, message: string, text: string) {
  const opened = await attempt<string>({ call: "branch", session: id, message });
  if (!opened) return;
  showSession(opened, "beside");
  setTimeout(() => composeIn(opened, text), 300);
}

/** Opens Claude's own interface in a terminal of the session's project. */
export async function openTerminal(id: string, signIn: boolean) {
  const opened = await attempt<number>({ call: "terminal", session: id, signIn });
  const projectId = session(id)?.project;
  if (opened !== undefined && projectId) showTerminal(projectId, opened);
}

export function toggleRemote(id: string) {
  const set = async (on: boolean) => {
    const done = await attempt<Done>({ call: "act", session: id, act: { act: "remote", on } });
    if (!done) return;
    toast(t(on ? "remoteOn" : "remoteOff"));
    if (on && done.url?.startsWith("https://")) await openUrl(done.url);
  };
  // Asking for it is the choice; no second question.
  void set(!session(id)?.remote);
}

/** Opens the central session, which starts and watches the sessions of other projects. */
export async function openCentral() {
  const id = await attempt<string>({ call: "openConductor" });
  if (!id) return;
  // Its view reaches the window a moment after the call returns.
  for (let tries = 0; tries < 40 && !session(id); tries++) await new Promise((done) => setTimeout(done, 100));
  showSession(id);
}

/** Sessions that the central session started get a pane each, as they come. */
let lastArrival: number | null = null;
onState((next) => {
  const seen = lastArrival;
  lastArrival = Math.max(lastArrival ?? 0, ...next.arrivals.map(({ seq }) => seq));
  // What came before this run of the window is not shown again.
  const fresh = seen === null ? [] : next.arrivals.filter(({ seq }) => seq > seen);
  // The state is in place once this update has ended.
  if (fresh.length) queueMicrotask(() => fresh.forEach(({ session }) => showSession(session, "beside")));
});
