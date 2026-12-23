// Everything that can be done from anywhere: for the command palette, shortcuts and the voice.
import { waiting } from "./Approvals";
import { runPrompt } from "./Control";
import {
  archiveSession,
  closeSession,
  copyConversation,
  focusApproval,
  focusPane,
  newCopy,
  newSession,
  newTerminal,
  nextWaiting,
  openCentral,
  openPage,
  openTerminal,
  pickFolder,
  saveConversation,
  showSession,
  split,
  stopAll,
  toggleRemote,
  toggleTerminal,
  toggleZoom,
} from "./actions";
import { act, continueOrStart, isLive, program } from "./debug";
import { type View, setView, treeProject, view } from "./files";
import type { Topic } from "./generated/Topic";
import { doGit, gitOf } from "./git";
import {
  COMMANDS,
  type CommandId,
  SHORTCUTS,
  canEdit,
  chordOf,
  commandsFor,
  isLetter,
  keysOf,
  runInEditor,
  scopeOf,
} from "./keys";
import {
  attempt,
  dialog,
  focused,
  messagesOnly,
  openWorkspace,
  pane,
  panes,
  project,
  saveLayout,
  session,
  sessionTitle,
  setDialog,
  setMessagesOnly,
  setSidebar,
  setTheme,
  sidebar,
  state,
  type Theme,
  workspaces,
} from "./store";
import { type Key, THEME_NAMES, t } from "./text";
import { voiceCommand } from "./voice";

export const isWorking = (id: string | undefined) =>
  ["running", "starting", "background", "needsYou"].includes(session(id)?.phase ?? "");

export const toggleSidebar = () => {
  setSidebar(!sidebar());
  saveLayout();
};
/** Shows a part of the sidebar and goes to it. With `toggle`, hides it if it is there already. */
export function showView(wanted: View, toggle = false) {
  if (toggle && sidebar() && view() === wanted) return toggleSidebar();
  setView(wanted);
  setSidebar(true);
  saveLayout();
  requestAnimationFrame(() => document.querySelector<HTMLElement>(".sidebar [data-first]")?.focus());
}

const currentSession = () => session(pane(focused())?.session);
const here = () => treeProject()?.id;
const stopSession = () => {
  const id = currentSession()?.id;
  if (id) void attempt({ call: "interrupt", session: id });
};

/** A debugger command that only works while the program is paused, or only while it runs. */
const step = (what: "stepOver" | "stepIn" | "stepOut") => () => {
  if (program()?.phase === "paused") act({ act: what });
};

const RUN: Partial<Record<CommandId, () => unknown>> = {
  palette: () => setDialog({ kind: "palette" }),
  openFile: () => setDialog({ kind: "files" }),
  sidebar: toggleSidebar,
  sessions: () => showView("projects"),
  files: () => showView("files"),
  search: () => showView("search"),
  git: () => showView("git"),
  problems: () => showView("problems"),
  debug: () => showView("debug"),
  terminal: () => toggleTerminal(),
  next: () => nextWaiting(),
  approvals: () => focusApproval(),
  split: () => split({}, "right"),
  zoom: () => toggleZoom(),
  focusView: () => setMessagesOnly(!messagesOnly()),
  voice: () => voiceCommand(),
  dictate: () =>
    document.querySelector(`[data-pane="${focused()}"]`)?.dispatchEvent(new CustomEvent("dictate")),
  addProject: () => pickFolder(),
  newSession: () => (here() ? newSession(here() ?? "") : pickFolder()),
  newTerminal: () => here() && newTerminal(here() ?? ""),
  prompts: () => setDialog({ kind: "prompts" }),
  broadcast: () => setDialog({ kind: "broadcast" }),
  central: () => void openCentral(),
  actionLog: () => setDialog({ kind: "log" }),
  stopSession,
  startDebugging: () => continueOrStart(),
  stopDebugging: () => act({ act: "stop" }),
  restartDebugging: () => act({ act: "restart" }),
  pause: () => program()?.phase !== "paused" && act({ act: "pause" }),
  stepOver: step("stepOver"),
  stepIn: step("stepIn"),
  stepOut: step("stepOut"),
};

export const canRun = (id: string) => {
  if (scopeOf(id) === "debug") {
    const now = program();
    return !!now && (id === "restartDebugging" || isLive(now));
  }
  return id in RUN;
};
export const runCommand = (id: string) => void RUN[id as CommandId]?.();
export const labelOf = (id: string) => {
  const own = SHORTCUTS[id as CommandId];
  return own ? t(own[0]) : id;
};

// ----- the keyboard -----

/** The browser inside the window would do something with these. */
const BROWSER = /^(Ctrl\+[FGRSJUHPOWN]|Ctrl\+Shift\+[IJCRWN]|F3|F5|F7|F11|F12|Shift\+F5|Ctrl\+F5)$/;

export function shortcut(event: KeyboardEvent) {
  const stop = () => {
    event.preventDefault();
    event.stopPropagation();
  };
  if (isLetter(event)) return;
  const chord = chordOf(event);
  // A program in a terminal has its own use for these, unless one is being debugged.
  const inTerminal = !!(event.target as HTMLElement).closest?.(".terminal-part");
  const now = program();
  if (inTerminal && /^(Shift\+|Ctrl\+)*F\d+$/.test(chord) && !(now && isLive(now))) return;
  const command = dialog() ? undefined : commandsFor(chord).find((id) => scopeOf(id) !== "message" && canRun(id));
  if (command) {
    stop();
    return runCommand(command);
  }
  const digit = /^Ctrl\+([1-9])$/.exec(chord)?.[1];
  const target = digit && panes()[Number(digit) - 1];
  if (target) {
    stop();
    focusPane(target.id);
  } else if (BROWSER.test(chord)) {
    event.preventDefault();
  }
}

// ----- the palette -----

const TOPICS: [Topic, Key][] = [
  ["context", "contextUse"],
  ["usage", "usage"],
  ["mcp", "mcp"],
  ["plugins", "plugins"],
  ["skills", "skills"],
  ["hooks", "hooks"],
  ["memory", "memory"],
  ["instructions", "instructions"],
  ["permissions", "permissions"],
  ["agents", "agents"],
  ["styles", "styles"],
  ["chrome", "chrome"],
  ["sandbox", "sandbox"],
  ["status", "status"],
  ["settings", "settings"],
];

type Item = { label: string; note?: string; group: string; run: () => void };

export function paletteItems(): Item[] {
  const items: Item[] = [];
  const add = (group: Key, label: string, run: () => unknown, note?: string) =>
    items.push({ group: t(group), label, note, run: () => void run() });
  const look = (next: Theme) => () => {
    setTheme(next);
    saveLayout();
  };
  for (const one of state.sessions) {
    add("sessions", sessionTitle(one), () => showSession(one.id), project(one.project)?.name);
  }
  const now = currentSession();
  if (now) {
    const { id } = now;
    const name = sessionTitle(now);
    const mine = (label: string, run: () => unknown) => add("thisSession", label, run, name);
    if (isWorking(id)) mine(t("stopSession"), stopSession);
    for (const [topic, label] of TOPICS) mine(t(label), () => openPage(id, topic));
    mine(t("rewindTo"), () => setDialog({ kind: "rewindTo", session: id }));
    mine(t("rename"), () => setDialog({ kind: "rename", session: id }));
    mine(t("copyConversation"), () => copyConversation(id));
    mine(t("saveConversation"), () => saveConversation(id));
    mine(t("remote"), () => toggleRemote(id));
    mine(t("terminal"), () => openTerminal(id, false));
    mine(t("archive"), () => archiveSession(id));
    mine(t("closeSession"), () => closeSession(id));
  }
  for (const id of COMMANDS) {
    const label = t(SHORTCUTS[id][0]);
    if (id === "palette") continue;
    if (scopeOf(id) === "editor") {
      if (canEdit(id)) add("editor", label, () => runInEditor(id), keysOf(id));
    } else if (canRun(id) && id !== "stopSession") {
      add("general", label, () => runCommand(id), keysOf(id));
    }
  }
  const git = gitOf(here())?.status;
  const id = here() ?? "";
  if (git) {
    const name = project(id)?.name;
    if (git.remote) {
      add("sourceControl", t("fetch"), () => doGit(id, { git: "fetch" }), name);
      add("sourceControl", t("push"), () => doGit(id, { git: "push" }), name);
      add("sourceControl", t("newPullRequest"), () => setDialog({ kind: "pullRequest", project: id }), name);
    }
    if (git.upstream) add("sourceControl", t("pull"), () => doGit(id, { git: "pull" }), name);
    for (const what of ["switch", "merge", "delete"] as const) {
      add("sourceControl", t(`${what}Branch`), () => setDialog({ kind: "branches", project: id, what }), name);
    }
  }
  for (const one of state.projects) {
    add("projects", t("newSession"), () => newSession(one.id), one.name);
    add("projects", t("savedConversations"), () => setDialog({ kind: "saved", project: one.id }), one.name);
    add("projects", t("newTerminal"), () => newTerminal(one.id), one.name);
    if (!one.parent) add("projects", t("newCopy"), () => newCopy(one.id), one.name);
  }
  for (const prompt of state.prompts) {
    if (prompt.project) add("prompts", prompt.name, () => runPrompt(prompt.id), project(prompt.project)?.name);
  }
  for (const space of workspaces()) {
    add("workspace", t("workspaceNamed", { name: space.name }), () => openWorkspace(space.id));
  }
  add("settings", t("shortcuts"), () => setDialog({ kind: "shortcuts" }));
  add("settings", t("themeSystem"), look("system"));
  for (const [name, key] of Object.entries(THEME_NAMES)) {
    add("settings", t("themeNamed", { name: t(key) }), look(name as Theme));
  }
  add("general", t("stopAll"), stopAll, "Ctrl+Shift+Alt+Escape");
  return items;
}

// ----- the voice -----

/** Tools that change nothing. Only these can be allowed by voice. */
const HARMLESS = ["Read", "Glob", "Grep", "LS", "WebSearch", "TodoWrite", "BashOutput"];

const nameOf = (id: string) => project(id)?.name ?? "";
const join = (parts: string[]) => parts.join(". ");

function whatWaits(): string {
  const asks = waiting().map(({ session, approval }) =>
    t("saysAsks", { name: nameOf(session.project), tool: approval.tool.replace(/^mcp__/, "").replaceAll("_", " ") }),
  );
  const done = state.sessions.filter((one) => ["idle", "asleep"].includes(one.phase) && one.summary);
  const recent = done.toSorted((a, b) => b.since - a.since).slice(0, 3);
  if (!asks.length) return t("saysNothing");
  return join([...asks.slice(0, 5), ...recent.map((one) => t("saysDone", { name: nameOf(one.project) }))]);
}

function whatRuns(): string {
  const busy = state.sessions.filter((one) => isWorking(one.id));
  if (!busy.length) return t("saysQuiet");
  return join(
    busy.slice(0, 6).map((one) => `${nameOf(one.project)}: ${one.activity ?? t("running")}`),
  );
}

function decide(allow: boolean): string {
  const [first] = waiting();
  if (!first) return t("saysNothing");
  const { session: owner, approval } = first;
  focusApproval(approval.request);
  if (allow && !HARMLESS.includes(approval.tool)) return t("saysNeedsClick", { tool: approval.tool });
  const answer = allow
    ? ({ kind: "allow", always: false, input: null } as const)
    : ({ kind: "deny", message: "" } as const);
  void attempt({ call: "decide", session: owner.id, request: approval.request, answer });
  return t(allow ? "saysAllowed" : "saysDenied");
}

/** What can be said, and what it does. A returned text is read aloud. */
export function voiceCommands(): Map<string, () => string | void> {
  const all = new Map<string, () => string | void>();
  const say = (phrases: string[], run: () => unknown) => {
    for (const phrase of phrases) {
      all.set(phrase, () => {
        const answer = run();
        return typeof answer === "string" ? answer : undefined;
      });
    }
  };
  say(["what is waiting", "what's waiting", "who needs me", "anything for me"], whatWaits);
  say(["what is running", "what's running", "status"], whatRuns);
  say(["next", "next one", "show the next one"], () => void nextWaiting());
  say(["read it", "read the answer", "read it to me"], () => currentSession()?.summary ?? t("saysNothing"));
  say(["allow", "yes allow it", "approve"], () => decide(true));
  say(["deny", "no", "do not allow it", "refuse"], () => decide(false));
  say(["stop", "stop this one"], () => void stopSession());
  say(["stop everything", "stop all"], () => void stopAll());
  say(["new session"], () => void RUN.newSession?.());
  say(["show the files", "show files"], () => showView("files"));
  say(["show git", "show the changes"], () => showView("git"));
  say(["show the terminal", "hide the terminal"], () => void toggleTerminal());
  say(["show the sessions", "show the projects"], () => showView("projects"));
  say(["only messages"], () => void RUN.focusView?.());
  for (const one of state.projects.slice(0, 50)) {
    const name = one.name.replace(/[-_.]+/g, " ");
    say([`open ${name}`, `go to ${name}`], () => {
      const own = state.sessions.filter((session) => session.project === one.id);
      const last = own.toSorted((a, b) => b.since - a.since)[0];
      if (last) showSession(last.id);
      else void newSession(one.id);
    });
  }
  return all;
}
