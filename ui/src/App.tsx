import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { UserAttentionType, getCurrentWindow } from "@tauri-apps/api/window";
import { For, Match, Show, Switch, createEffect, onCleanup } from "solid-js";

import { Approvals, waiting } from "./Approvals";
import {
  ActionLog,
  Broadcast,
  Prompts,
  SavedConversations,
  WorkspaceMenu,
  otherNeeds,
  sessionMenu,
} from "./Control";
import { Panes, drag, startDrag } from "./Panes";
import { ShortcutsDialog } from "./Shortcuts";
import {
  addFolder,
  closeSession,
  mergeCopy,
  newCopy,
  newSession,
  newTerminal,
  nextWaiting,
  pickFolder,
  removeCopy,
  removeProject,
  showSession,
  stopAll,
  trust,
} from "./actions";
import type { Project } from "./generated/Project";
import type { Session } from "./generated/Session";
import { FilesView, OpenFile, SearchView } from "./Explorer";
import { PageDialog, ProjectTheme, RenameDialog, RewindDialog, RewindPicker, TasksDialog } from "./Pages";
import { BranchPicker, GitView, PullRequestDialog, TextDialog, onShowGit } from "./GitView";
import { type View, treeProject, view } from "./files";
import { ProblemCount, ProblemsView, PlacesDialog } from "./Problems";
import { problemCount, setLanguages } from "./code";
import { isWorking, paletteItems, shortcut, showView } from "./commands";
import { hint } from "./keys";
import { MenuBar } from "./MenuBar";
import { listening, voiceCommand } from "./voice";
import { Console, DebugBar, DebugView } from "./DebugView";
import { isLive as isRunning, onShowDebug } from "./debug";
import { gitOf } from "./git";
import {
  Icon,
  IconButton,
  Mark,
  Menu,
  type MenuItem,
  Modal,
  Picker,
  PointMenu,
  openMenu,
} from "./parts";
import {
  type Dialog,
  approvalsOpen,
  attempt,
  clock,
  connection,
  dialog,
  focused,
  loaded,
  onOpen,
  onShow,
  onState,
  pane as paneWith,
  panes,
  project,
  projectOf,
  putInWorkspace,
  quiet,
  session,
  sessionTitle,
  setApprovalsOpen,
  setDialog,
  setNotifications,
  setToasts,
  shownProjects,
  SIDEBAR_MAX,
  SIDEBAR_MIN,
  saveLayout,
  setSidebarWidth,
  sidebar,
  sidebarWidth,
  state,
  theme,
  toasts,
  unread,
  workspaces,
} from "./store";
import { elapsed, language, memory, plain, rightToLeft, t } from "./text";

const isLive = (session: Session) => !["asleep", "crashed"].includes(session.phase);
// ----- left side -----

function ActivityBar() {
  const news = () => state.sessions.filter(unread).length;
  const needs = () => waiting().length + otherNeeds();
  const on = (wanted: View) => sidebar() && view() === wanted;
  const changes = () => gitOf(treeProject()?.id)?.status?.files.length ?? 0;
  return (
    <nav class="activity-bar">
      <IconButton icon="chat" label={t("sessions")} pressed={on("projects")} onClick={() => showView("projects", true)} />
      <div class="with-badge">
        <IconButton icon="files" label={`${t("files")}${hint("files")}`} pressed={on("files")} onClick={() => showView("files", true)} />
        <Show when={state.reviews.length}>
          <span class="badge quiet">{state.reviews.length}</span>
        </Show>
      </div>
      <IconButton icon="search" label={`${t("searchFiles")}${hint("search")}`} pressed={on("search")} onClick={() => showView("search", true)} />
      <div class="with-badge">
        <IconButton icon="git" label={`${t("sourceControl")}${hint("git")}`} pressed={on("git")} onClick={() => showView("git", true)} />
        <Show when={changes()}>
          <span class="badge quiet">{changes() > 999 ? "1k+" : changes()}</span>
        </Show>
      </div>
      <div class="with-badge">
        <IconButton icon="debug" label={`${t("debug")}${hint("debug")}`} pressed={on("debug")} onClick={() => showView("debug", true)} />
        <Show when={state.debug.filter(isRunning).length}>
          {(count) => <span class="badge quiet">{count()}</span>}
        </Show>
      </div>
      <hr />
      <div class="with-badge">
        <IconButton
          icon="bell"
          label={`${t("approvals")}${hint("approvals")}`}
          pressed={approvalsOpen() || needs() > 0}
          onClick={() => setApprovalsOpen(!approvalsOpen())}
        />
        <Show when={needs()}>
          <span class="badge">{needs()}</span>
        </Show>
      </div>
      <div class="with-badge">
        <IconButton icon="next" label={`${t("nextWaiting")}${hint("next")}`} onClick={nextWaiting} />
        <Show when={news()}>
          <span class="badge quiet">{news()}</span>
        </Show>
      </div>
      <span class="space" />
      <IconButton
        icon="microphone"
        label={`${t("voiceCommand")}${hint("voice")}`}
        pressed={listening()}
        onClick={() => void voiceCommand()}
      />
      <IconButton
        icon="list"
        label={`${t("palette")}${hint("palette")}`}
        onClick={() => setDialog({ kind: "palette" })}
      />
    </nav>
  );
}

function SessionRow(props: { session: Session }) {
  const shown = () => panes().find((pane) => pane.session === props.session.id)?.id;
  const detail = () => {
    const now = props.session;
    if (now.phase === "needsYou") return t("needsYou");
    if (isWorking(now.id)) return now.activity ?? t(now.phase);
    return now.error ?? now.summary ?? "";
  };
  return (
    <div
      class="session"
      classList={{ shown: !!shown(), current: !!shown() && shown() === focused() }}
      onContextMenu={(event) =>
        openMenu(event, sessionMenu(props.session.id, () => closeSession(props.session.id)))
      }
      onPointerDown={(event) =>
        startDrag(
          event,
          { contents: { session: props.session.id } },
          sessionTitle(props.session),
        )
      }
    >
      <button
        type="button"
        class="session-main"
        onClick={(event) => showSession(props.session.id, event.ctrlKey ? "beside" : "here")}
        onAuxClick={(event) => event.button === 1 && showSession(props.session.id, "beside")}
      >
        <Mark session={props.session} />
        <span class="session-title" dir="auto">
          {sessionTitle(props.session)}
        </span>
        <Show when={isWorking(props.session.id)}>
          <span class="faint">{elapsed(clock() - props.session.since)}</span>
        </Show>
        <Show when={detail()}>
          <span class="session-detail" dir="auto">
            {detail()}
          </span>
        </Show>
      </button>
      <IconButton icon="close" label={t("closeSession")} onClick={() => closeSession(props.session.id)} />
    </div>
  );
}

function Sidebar() {
  const pull = (event: PointerEvent) => {
    const bar = event.currentTarget as HTMLElement;
    const left = bar.parentElement?.getBoundingClientRect().left ?? 0;
    bar.setPointerCapture(event.pointerId);
    const move = (at: PointerEvent) =>
      setSidebarWidth(Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, Math.round(at.clientX - left))));
    const stop = () => {
      bar.removeEventListener("pointermove", move);
      bar.removeEventListener("pointerup", stop);
      bar.removeEventListener("pointercancel", stop);
      saveLayout();
    };
    bar.addEventListener("pointermove", move);
    bar.addEventListener("pointerup", stop);
    bar.addEventListener("pointercancel", stop);
    event.preventDefault();
  };
  return (
    <div class="sidebar" style={{ width: `${sidebarWidth()}px` }}>
      <div
        class="side-sash"
        role="separator"
        aria-orientation="vertical"
        aria-label={t("resizeSidebar")}
        onPointerDown={pull}
        onDblClick={() => {
          setSidebarWidth(240);
          saveLayout();
        }}
      />
      <Switch>
        <Match when={view() === "projects"}>
          <Projects />
        </Match>
        <Match when={view() === "files"}>
          <FilesView />
        </Match>
        <Match when={view() === "search"}>
          <SearchView />
        </Match>
        <Match when={view() === "git"}>
          <GitView />
        </Match>
        <Match when={view() === "problems"}>
          <ProblemsView />
        </Match>
        <Match when={view() === "debug"}>
          <DebugView />
        </Match>
      </Switch>
    </div>
  );
}

function Projects() {
  /** Copies follow the project they belong to. */
  const ordered = () => {
    const all = shownProjects();
    return all
      .filter(({ parent }) => !parent)
      .flatMap((own) => [own, ...all.filter(({ parent }) => parent === own.id)]);
  };
  const menu = (project: Project): MenuItem[] => {
    const owner = state.projects.find(({ id }) => id === project.parent);
    const loud = !quiet().includes(project.id);
    const spaces = owner ? [] : workspaces();
    const items: MenuItem[] = [
      { label: t("newSession"), run: () => void newSession(project.id) },
      { label: `${t("newCopy")}…`, run: () => newCopy(project.id) },
      { label: t("newTerminal"), run: () => void newTerminal(project.id) },
      { label: t("savedConversations"), run: () => setDialog({ kind: "saved", project: project.id }) },
      { label: t("prompts"), run: () => setDialog({ kind: "prompts", project: project.id }) },
      { label: t("actionLog"), run: () => setDialog({ kind: "log", project: project.id }) },
      {
        label: t("languageServers"),
        checked: project.languages,
        run: () => void setLanguages(project.id, !project.languages),
      },
      { label: `${t("themeForProject")}…`, run: () => setDialog({ kind: "projectTheme", project: project.id }) },
      { label: t("notifications"), checked: loud, run: () => setNotifications(project.id, !loud) },
    ];
    if (owner) {
      items.push(
        { label: t("mergeCopy", { name: owner.name }), run: () => void mergeCopy(project.id) },
        { label: `${t("removeCopy")}…`, danger: true, run: () => void removeCopy(project.id) },
      );
    } else {
      items.push({ label: t("removeProject"), danger: true, run: () => removeProject(project.id) });
    }
    if (spaces.length) items.push({ heading: true, label: t("showIn") });
    for (const { id, name, projects } of spaces) {
      const here = projects.includes(project.id);
      items.push({ label: name, checked: here, run: () => putInWorkspace(project.id, id, !here) });
    }
    return items;
  };
  return (
    <>
      <div class="side-title">
        <WorkspaceMenu />
        <span class="space" />
        <IconButton icon="plus" label={t("addProject")} onClick={() => void pickFolder()} />
      </div>
      <div class="side-list">
        <For each={ordered()}>
          {(project) => (
            <section class="project" classList={{ copy: !!project.parent }}>
              <div
                class="project-head"
                title={project.folder}
                onContextMenu={(event) => openMenu(event, menu(project))}
              >
                <Show when={project.parent}>
                  <Icon name="git" />
                </Show>
                <span class="project-name" dir="auto">
                  {project.name}
                </span>
                <Show when={project.profile === "full"}>
                  <span class="full-mark">{t("full")}</span>
                </Show>
                <span class="space" />
                <IconButton icon="plus" label={t("newSession")} onClick={() => void newSession(project.id)} />
                <Menu label={t("more")} items={() => menu(project)}>
                  <Icon name="more" />
                </Menu>
              </div>
              <Show when={!project.trusted}>
                <button
                  type="button"
                  class="untrusted"
                  onClick={() => setDialog({ kind: "trust", project: project.id })}
                >
                  {t("untrusted")}
                </button>
              </Show>
              <For each={state.sessions.filter((session) => session.project === project.id)}>
                {(session) => <SessionRow session={session} />}
              </For>
            </section>
          )}
        </For>
      </div>
    </>
  );
}

// ----- bottom -----

function StatusBar() {
  const live = () => state.sessions.filter(isLive).length;
  const limit = (label: string, percent: number | null | undefined) => (
    <Show when={percent != null}>
      <span classList={{ high: (percent ?? 0) >= 80 }}>
        {label} {Math.round(percent ?? 0)}%
      </span>
    </Show>
  );
  const here = () => projectOf(paneWith(focused()))?.id;
  const git = () => gitOf(here())?.status;
  return (
    <footer class="status-bar">
      <Show when={git()}>
        {(git) => (
          <button
            type="button"
            class="branch-now"
            title={t("switchBranch")}
            onClick={() => setDialog({ kind: "branches", project: here() ?? "", what: "switch" })}
          >
            <Icon name="git" />
            <span dir="ltr">
              {plain(git().branch ?? git().commit?.slice(0, 7) ?? "")}
              {git().files.length ? "*" : ""}
              {git().behind ? ` ${git().behind}↓` : ""}
              {git().ahead ? ` ${git().ahead}↑` : ""}
            </span>
          </button>
        )}
      </Show>
      <Show when={here() && state.languages.some((server) => server.project === here())}>
        <button type="button" class="branch-now" title={t("problems")} onClick={() => showView("problems", true)}>
          <ProblemCount {...(problemCount(here()) ?? { errors: 0, warnings: 0 })} />
        </button>
      </Show>
      <span>{t("live", { n: live() })}</span>
      <span>{t("asleepCount", { n: state.sessions.length - live() })}</span>
      <span title={t("shared", { n: state.sharedServers })}>{memory(state.memoryMb)}</span>
      <span>{t("freeMemory", { n: memory(state.freeMb) })}</span>
      <span class="space" />
      <Show when={state.desktop}>
        {(desktop) => (
          <button type="button" class="pc-use" onClick={() => showSession(desktop().session)}>
            {t(desktop().paused ? "desktopPaused" : "desktopInUse")}
          </button>
        )}
      </Show>
      {limit(t("fiveHour"), state.usage?.fiveHour)}
      {limit(t("week"), state.usage?.week)}
      <button type="button" class="stop-all" title={t("stopAllNote")} onClick={() => void stopAll()}>
        <Icon name="stop" />
        {t("stopAll")}
      </button>
    </footer>
  );
}

// ----- dialogs -----

const Palette = (props: { onDone: () => void }) => (
  <Picker label={t("palette")} items={paletteItems()} onDone={props.onDone} />
);

function Question(props: {
  title: string;
  note: string;
  extra?: string;
  action: string;
  danger?: boolean;
  run: () => void;
  other?: { label: string; run: () => void };
  onDone: () => void;
}) {
  return (
    <Modal label={props.title} class="question" onClose={props.onDone}>
      <h2 dir="auto">{props.title}</h2>
      <Show when={props.extra}>
        <p class="path" dir="ltr">
          {props.extra}
        </p>
      </Show>
      <p dir="auto">{props.note}</p>
      <div class="buttons">
        <button
          type="button"
          class={props.danger ? "danger" : "primary"}
          onClick={() => {
            props.onDone();
            props.run();
          }}
        >
          {props.action}
        </button>
        <Show when={props.other}>
          {(other) => (
            <button
              type="button"
              onClick={() => {
                const { run } = other();
                props.onDone();
                run();
              }}
            >
              {other().label}
            </button>
          )}
        </Show>
        <button type="button" autofocus onClick={props.onDone}>
          {t("cancel")}
        </button>
      </div>
    </Modal>
  );
}

function Dialogs() {
  const done = (of: Dialog) => () => dialog() === of && setDialog(null);
  return (
    <Show when={dialog()} keyed>
      {(open) => (
        <Switch>
          <Match when={open.kind === "trust" && open}>
            {(open) => (
              <Question
                title={t("trustTitle")}
                extra={project(open().project)?.folder}
                note={t("trustNote")}
                action={t("trust")}
                run={() => void trust(open().project)}
                onDone={done(open())}
              />
            )}
          </Match>
          <Match when={open.kind === "confirm" && open}>
            {(open) => <Question danger {...open()} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "saved" && open}>
            {(open) => <SavedConversations project={open().project} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "page" && open}>
            {(open) => <PageDialog session={open().session} topic={open().topic} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "projectTheme" && open}>
            {(open) => <ProjectTheme project={open().project} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "tasks" && open}>
            {(open) => <TasksDialog session={open().session} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "rename" && open}>
            {(open) => <RenameDialog session={open().session} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "rewindTo" && open}>
            {(open) => <RewindPicker session={open().session} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "rewind" && open}>
            {(open) => (
              <RewindDialog
                session={open().session}
                message={open().message}
                text={open().text}
                onDone={done(open())}
              />
            )}
          </Match>
          <Match when={open.kind === "branches" && open}>
            {(open) => <BranchPicker project={open().project} what={open().what} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "pullRequest" && open}>
            {(open) => <PullRequestDialog project={open().project} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "text" && open}>
            {(open) => <TextDialog {...open()} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "places" && open}>
            {(open) => <PlacesDialog {...open()} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "log" && open}>
            {(open) => <ActionLog project={open().project} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "prompts" && open}>
            {(open) => <Prompts project={open().project} onDone={done(open())} />}
          </Match>
          <Match when={open.kind === "broadcast"}>
            <Broadcast onDone={done(open)} />
          </Match>
          <Match when={open.kind === "shortcuts"}>
            <ShortcutsDialog onDone={done(open)} />
          </Match>
          <Match when={open.kind === "files"}>
            <OpenFile onDone={done(open)} />
          </Match>
          <Match when={open.kind === "palette"}>
            <Palette onDone={done(open)} />
          </Match>
        </Switch>
      )}
    </Show>
  );
}

// ----- notifications -----

/** Collects news for a moment, so that several sessions make one notification. */
function watchForNews() {
  let news = new Map<string, { title: string; body: string; session: string }>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const tell = async () => {
    const list = [...news.values()];
    news = new Map();
    const [first] = list;
    if (document.hasFocus() || !first) return;
    await getCurrentWindow().requestUserAttention(UserAttentionType.Informational);
    const one = list.length === 1;
    const title = one ? first.title : t("attentionMany", { n: list.length });
    const names = list.slice(0, 5).map((item) => item.title);
    // A click goes to the session that has waited longest.
    await invoke("notify", {
      title: plain(title),
      body: plain(one ? first.body : names.join("\n")),
      session: first.session,
    });
  };
  const add = (key: string, title: string, body: string, session: string) => {
    news.set(key, { title, body, session });
    clearTimeout(timer);
    timer = setTimeout(() => void tell().catch(() => {}), 1500);
  };
  onState((next) => {
    if (!loaded()) return;
    const name = (id: string | null) => project(id)?.name ?? "";
    for (const item of next.sessions) {
      const before = session(item.id);
      if (!before || quiet().includes(item.project)) continue;
      const text =
        item.approvals.length > before.approvals.length
          ? t("needsYou")
          : item.phase === "crashed" && before.phase !== "crashed"
            ? t("crashed")
            : item.turns > before.turns
              ? (item.summary ?? t("unread"))
              : null;
      if (text === null) continue;
      add(item.id, `${name(item.project)}: ${sessionTitle(item)}`, text, item.id);
    }
    for (const prompt of next.prompts) {
      const before = state.prompts.find(({ id }) => id === prompt.id);
      if (prompt.missed === null || before?.missed === prompt.missed) continue;
      add(prompt.id, `${name(prompt.project)}: ${prompt.name}`, t("missed"), "");
    }
  });
}

// ----- everything together -----

/** Esc stops the session in use. Everything else on the keyboard is in commands.ts. */
function onKey(event: KeyboardEvent) {
  if (event.key !== "Escape") return event.defaultPrevented ? undefined : shortcut(event);
  // Esc in a menu or a drag belongs to that menu or drag.
  if (dialog() || event.defaultPrevented || drag() || document.querySelector(":popover-open")) return;
  const current = session(paneWith(focused())?.session);
  if (!(event.target as HTMLElement).closest(".chat-part") || !current || !isWorking(current.id)) return;
  event.preventDefault();
  event.stopPropagation();
  void attempt({ call: "interrupt", session: current.id });
}

export function App() {
  createEffect(() => {
    const page = document.documentElement;
    page.dir = rightToLeft() ? "rtl" : "ltr";
    page.lang = language();
    if (theme() === "system") delete page.dataset.theme;
    else page.dataset.theme = theme();
  });
  watchForNews();
  onOpen((folder) => void addFolder(folder));
  onShow((id) => (session(id) ? showSession(id) : setApprovalsOpen(true)));
  onShowGit(() => showView("git"));
  onShowDebug(() => showView("debug"));

  // Children run first, so a message box can use Esc before this does.
  addEventListener("keydown", onKey);
  onCleanup(() => removeEventListener("keydown", onKey));

  const dropping = getCurrentWebview().onDragDropEvent(({ payload }) => {
    if (payload.type !== "drop") return;
    const scale = devicePixelRatio;
    const at = document.elementFromPoint(payload.position.x / scale, payload.position.y / scale);
    // The part under the pointer decides what to do with files.
    const part = at?.closest(".terminal-part, .chat-part");
    if (part?.querySelector("textarea")) {
      part.dispatchEvent(new CustomEvent("files", { detail: payload.paths, bubbles: true }));
    } else {
      void (async () => {
        for (const path of payload.paths.slice(0, 20)) await addFolder(path);
      })();
    }
  });
  onCleanup(() => void dropping.then((stop) => stop()));

  return (
    <div class="app">
      <MenuBar />
      <ActivityBar />
      <Show when={sidebar()}>
        <Sidebar />
      </Show>
      <main>
        <Show when={connection() ?? state.problem}>
          {(problem) => (
            <div class="problem" role="alert" dir="auto">
              {problem()}
            </div>
          )}
        </Show>
        <Show when={loaded()} fallback={<p class="empty">{t("connecting")}</p>}>
          <DebugBar />
          <Panes />
          <Console />
        </Show>
      </main>
      <Approvals />
      <StatusBar />
      <Dialogs />
      <PointMenu />
      <div class="toasts" role="status">
        <Show when={listening()}>
          <div class="toast">
            <Icon name="microphone" /> {t("voiceListening")}
          </div>
        </Show>
        <For each={toasts()}>
          {(toast) => (
            <div class="toast" classList={{ error: toast.error }} dir="auto">
              {toast.text}
              <IconButton
                icon="close"
                label={t("close")}
                onClick={() => setToasts((list) => list.filter((other) => other !== toast))}
              />
            </div>
          )}
        </For>
      </div>
      <Show when={drag()}>
        {(drag) => (
          <div class="dragged" dir="auto" style={{ left: `${drag().x + 12}px`, top: `${drag().y + 12}px` }}>
            {drag().label}
          </div>
        )}
      </Show>
    </div>
  );
}
