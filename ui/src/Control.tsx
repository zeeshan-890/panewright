// The control centre: workspaces, the action log, saved prompts, and one message to many projects.
import { For, Show, createEffect, createMemo, createSignal, on } from "solid-js";

import { archiveSession, newSession, showSession } from "./actions";
import type { ActionFilter } from "./generated/ActionFilter";
import type { Actions } from "./generated/Actions";
import type { LoggedAction } from "./generated/LoggedAction";
import type { Prompt } from "./generated/Prompt";
import type { SavedSession } from "./generated/SavedSession";
import type { Schedule } from "./generated/Schedule";
import { Icon, Menu, type MenuItem, Modal, Picker } from "./parts";
import {
  attempt,
  deleteWorkspace,
  newWorkspace,
  openWorkspace,
  project,
  renameWorkspace,
  session,
  sessionTitle,
  setDialog,
  shownProjects,
  state,
  toast,
  workspace,
  workspaces,
} from "./store";
import { type Key, plain, t } from "./text";

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const exact = new Intl.DateTimeFormat(undefined, {
  month: "short",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
});

// ----- workspaces -----

/** The title of the project list, which is also where workspaces are chosen. */
export function WorkspaceMenu() {
  const ask = (title: Key, action: Key, value: string, run: (name: string) => void) =>
    setDialog({
      kind: "text",
      title: t(title),
      note: title === "newWorkspace" ? t("newWorkspaceNote") : "",
      action: t(action),
      value,
      run: (name) => run(name.slice(0, 60)),
    });
  const items = (): MenuItem[] => {
    const now = workspace();
    const all: MenuItem[] = workspaces().map(({ id, name }) => ({
      label: name,
      checked: id === now?.id,
      run: () => openWorkspace(id),
    }));
    all.push({
      label: `${t("newWorkspace")}…`,
      run: () => ask("newWorkspace", "create", "", newWorkspace),
    });
    if (!now) return all;
    all.push(
      {
        label: `${t("renameWorkspace")}…`,
        run: () =>
          ask("renameWorkspace", "rename", now.name, (name) => renameWorkspace(now.id, name)),
      },
      {
        label: `${t("deleteWorkspace")}…`,
        danger: true,
        run: () =>
          setDialog({
            kind: "confirm",
            title: t("deleteWorkspaceAsk", { name: now.name }),
            note: t("deleteWorkspaceNote"),
            action: t("delete"),
            run: () => deleteWorkspace(now.id),
          }),
      },
    );
    return all;
  };
  return (
    <Menu label={t("workspace")} class="workspace-pick" items={items}>
      <span class="target" dir="auto">
        {workspace()?.name ?? t("projects")}
      </span>
      <Icon name="chevron" />
    </Menu>
  );
}

// ----- saved conversations -----

function ageOf(time: number): Key {
  const midnight = new Date().setHours(0, 0, 0, 0);
  const day = 24 * 3600 * 1000;
  if (time >= midnight) return "today";
  if (time >= midnight - day) return "yesterday";
  return time >= midnight - 6 * day ? "thisWeek" : "older";
}

export function SavedConversations(props: { project: string; onDone: () => void }) {
  const [list, setList] = createSignal<SavedSession[] | null>(null);
  const [all, setAll] = createSignal(false);
  void attempt<SavedSession[]>({ call: "listSaved", project: props.project }).then((found) =>
    setList(found ?? []),
  );
  const archive = async (saved: SavedSession) => {
    const on = !saved.archived;
    const done = await attempt({ call: "archive", conversation: saved.id, on });
    if (done === undefined) return;
    const changed = { ...saved, archived: on };
    setList((list) => list?.map((other) => (other === saved ? changed : other)) ?? null);
  };
  const archived = () => (list() ?? []).filter((saved) => saved.archived).length;
  const rows = () =>
    (list() ?? [])
      .filter((saved) => all() || !saved.archived)
      .map((saved) => ({
        group: t(ageOf(saved.modified)),
        label: saved.title || t("untitled"),
        note: `${saved.archived ? `${t("archived")} · ` : ""}${when.format(saved.modified)}`,
        run: () => void newSession(props.project, saved.id),
        side: {
          icon: saved.archived ? ("undo" as const) : ("archive" as const),
          label: t(saved.archived ? "unarchive" : "archive"),
          run: () => void archive(saved),
        },
      }));
  const more = () =>
    all() || !archived()
      ? []
      : [{ label: t("showArchived", { n: archived() }), stay: true, run: () => void setAll(true) }];
  return (
    <Picker
      label={`${t("savedConversations")}: ${project(props.project)?.name ?? ""}`}
      empty={list() ? undefined : t("loading")}
      limit={500}
      onDone={props.onDone}
      items={[...rows(), ...more()]}
    />
  );
}

// ----- the action log -----

const HOUR = 3600 * 1000;
const TIMES: [Key, () => number | null][] = [
  ["anyTime", () => null],
  ["lastHour", () => Date.now() - HOUR],
  ["today", () => new Date().setHours(0, 0, 0, 0)],
  ["thisWeek", () => Date.now() - 7 * 24 * HOUR],
];
/** The part of an input that says what was done. A long input was cut, and is shown as it is. */
function gist(input: string): string {
  try {
    const all = JSON.parse(input) as Record<string, unknown>;
    const names = ["command", "file_path", "notebook_path", "url", "query", "pattern", "path"];
    const name = names.find((name) => typeof all[name] === "string");
    return name ? String(all[name]) : input;
  } catch {
    return input;
  }
}
const COMMON_TOOLS = ["Bash", "PowerShell", "Edit", "Write", "Read", "Grep", "Glob", "WebFetch"];
const OUTCOMES: Record<string, Key> = {
  called: "logCalled",
  allowed: "logAllowed",
  "always allowed": "logAlways",
  denied: "logDenied",
};

export function ActionLog(props: { project?: string; onDone: () => void }) {
  const [owner, setOwner] = createSignal(props.project ?? "");
  const [tool, setTool] = createSignal("");
  const [time, setTime] = createSignal(0);
  const [text, setText] = createSignal("");
  const [found, setFound] = createSignal<Actions | null>(null);
  const [open, setOpen] = createSignal<number | null>(null);
  const [tools, setTools] = createSignal<string[]>(COMMON_TOOLS);
  let asked = 0;
  const load = async (more = false) => {
    const mine = ++asked;
    const filter: ActionFilter = {
      project: owner() || null,
      tool: tool() || null,
      text: text().trim(),
      since: TIMES[time()]?.[1]() ?? null,
      before: more ? (found()?.list.at(-1)?.at ?? null) : null,
    };
    const next = await attempt<Actions>({ call: "listActions", filter });
    if (!next || mine !== asked) return;
    setFound(more ? { list: [...(found()?.list ?? []), ...next.list], more: next.more } : next);
    setTools((known) => [...new Set([...known, ...next.list.map((action) => action.tool)])]);
  };
  let typing: ReturnType<typeof setTimeout> | undefined;
  createEffect(on([owner, tool, time], () => void load()));
  const nameOf = (action: LoggedAction) =>
    state.projects.find(({ folder }) => folder === action.project)?.name ??
    action.project.split("\\").at(-1) ??
    "";
  return (
    <Modal label={t("actionLog")} class="page wide" onClose={props.onDone}>
      <header>
        <h2>{t("actionLog")}</h2>
        <span class="space" />
        <select
          aria-label={t("allProjects")}
          value={owner()}
          onChange={(event) => setOwner(event.currentTarget.value)}
        >
          <option value="">{t("allProjects")}</option>
          <For each={state.projects}>{({ id, name }) => <option value={id}>{name}</option>}</For>
        </select>
        <select
          aria-label={t("allTools")}
          value={tool()}
          onChange={(event) => setTool(event.currentTarget.value)}
        >
          <option value="">{t("allTools")}</option>
          <For each={tools()}>{(name) => <option value={name}>{name}</option>}</For>
        </select>
        <select
          aria-label={t("anyTime")}
          value={time()}
          onChange={(event) => setTime(Number(event.currentTarget.value))}
        >
          <For each={TIMES}>{([label], index) => <option value={index()}>{t(label)}</option>}</For>
        </select>
        <input
          type="text"
          autofocus
          placeholder={t("searchLog")}
          aria-label={t("searchLog")}
          onInput={(event) => {
            setText(event.currentTarget.value);
            clearTimeout(typing);
            typing = setTimeout(() => void load(), 200);
          }}
        />
      </header>
      <div class="page-body log">
        <For
          each={found()?.list}
          fallback={<p class="empty">{t(found() ? "noActions" : "loading")}</p>}
        >
          {(action) => (
            <>
              <button
                type="button"
                class="log-row"
                aria-expanded={open() === action.at}
                onClick={() => setOpen(open() === action.at ? null : action.at)}
              >
                <span class="faint">{exact.format(action.time)}</span>
                <span class="target" dir="auto">
                  {nameOf(action)}
                </span>
                <b>{plain(action.tool)}</b>
                <code class="target">{plain(gist(action.input))}</code>
                <span
                  classList={{
                    faint: action.outcome === "called",
                    refused: action.outcome === "denied",
                  }}
                >
                  {t(OUTCOMES[action.outcome] ?? "logCalled")}
                </span>
              </button>
              <Show when={open() === action.at}>
                <div class="log-more">
                  <pre class="output">{plain(action.input)}</pre>
                  <Show when={session(action.session)}>
                    {(session) => (
                      <button
                        type="button"
                        class="link"
                        onClick={() => {
                          const { id } = session();
                          props.onDone();
                          showSession(id);
                        }}
                      >
                        {sessionTitle(session())}
                      </button>
                    )}
                  </Show>
                </div>
              </Show>
            </>
          )}
        </For>
        <Show when={found()?.more}>
          <button type="button" class="link" onClick={() => void load(true)}>
            {t("showMore")}
          </button>
        </Show>
      </div>
    </Modal>
  );
}

// ----- prompts -----

const pad = (n: number) => String(n).padStart(2, "0");
const clockOf = (minute: number) => `${pad(Math.floor(minute / 60))}:${pad(minute % 60)}`;
const weekday = new Intl.DateTimeFormat(undefined, { weekday: "short" });
/** Monday first, as the host counts. 2024-01-01 was a Monday. */
const DAYS = Array.from({ length: 7 }, (_, day) => weekday.format(new Date(2024, 0, 1 + day)));

function scheduleText(schedule: Schedule): string {
  if (schedule.kind === "every") return t("everyN", { n: schedule.minutes });
  const days = schedule.days.length === 7 ? t("everyDay") : schedule.days.map((day) => DAYS[day]).join(", ");
  return `${clockOf(schedule.minute)}, ${days}`;
}

export async function runPrompt(id: string) {
  const opened = await attempt<string>({ call: "runPrompt", prompt: id });
  // Its session arrives with the next picture of everything.
  if (opened) setTimeout(() => session(opened) && showSession(opened), 200);
}

function PromptForm(props: { prompt: Prompt; onDone: () => void }) {
  const [draft, setDraft] = createSignal(props.prompt);
  const change = (part: Partial<Prompt>) => setDraft({ ...draft(), ...part });
  const schedule = () => draft().schedule;
  const kind = () => schedule()?.kind ?? "";
  const minute = () => {
    const now = schedule();
    return now?.kind === "at" ? now.minute : 9 * 60;
  };
  const days = () => {
    const now = schedule();
    return now?.kind === "at" ? now.days : [0, 1, 2, 3, 4];
  };
  const minutes = () => {
    const now = schedule();
    return now?.kind === "every" ? now.minutes : 60;
  };
  const choose = (kind: string) =>
    change({
      schedule:
        kind === "at"
          ? { kind, minute: minute(), days: days() }
          : kind === "every"
            ? { kind, minutes: minutes() }
            : null,
      project: draft().project ?? (kind ? (state.projects[0]?.id ?? null) : null),
    });
  const toggleDay = (day: number) => {
    const next = days().includes(day)
      ? days().filter((other) => other !== day)
      : [...days(), day].sort();
    change({ schedule: { kind: "at", minute: minute(), days: next } });
  };
  const save = async (event: SubmitEvent) => {
    event.preventDefault();
    const done = await attempt({ call: "savePrompt", prompt: draft() });
    if (done !== undefined) props.onDone();
  };
  return (
    <form class="page-body prompt-form" onSubmit={(event) => void save(event)}>
      <input
        type="text"
        dir="auto"
        autofocus
        maxlength="100"
        required
        placeholder={t("name")}
        aria-label={t("name")}
        value={props.prompt.name}
        onInput={(event) => change({ name: event.currentTarget.value })}
      />
      <textarea
        dir="auto"
        rows="7"
        required
        placeholder={t("promptText")}
        aria-label={t("promptText")}
        value={props.prompt.text}
        onInput={(event) => change({ text: event.currentTarget.value })}
      />
      <div class="prompt-when">
        <select
          aria-label={t("chooseProject")}
          value={draft().project ?? ""}
          onChange={(event) => change({ project: event.currentTarget.value || null })}
        >
          <option value="" disabled={!!schedule()}>
            {t("inEveryProject")}
          </option>
          <For each={state.projects}>{({ id, name }) => <option value={id}>{name}</option>}</For>
        </select>
        <select
          aria-label={t("schedule")}
          value={kind()}
          onChange={(event) => choose(event.currentTarget.value)}
        >
          <option value="">{t("noSchedule")}</option>
          <option value="at">{t("atTime")}</option>
          <option value="every">{t("againAndAgain")}</option>
        </select>
        <Show when={kind() === "every"}>
          <label>
            {t("every")}{" "}
            <input
              type="number"
              min="5"
              max="10080"
              required
              value={minutes()}
              onChange={(event) =>
                change({
                  schedule: {
                    kind: "every",
                    minutes: Math.round(event.currentTarget.valueAsNumber || 60),
                  },
                })
              }
            />{" "}
            {t("minutesUnit")}
          </label>
        </Show>
        <Show when={kind() === "at"}>
          <input
            type="time"
            required
            aria-label={t("atTime")}
            value={clockOf(minute())}
            onChange={(event) => {
              const [hour, rest] = event.currentTarget.value.split(":").map(Number);
              if (hour === undefined || rest === undefined) return;
              change({ schedule: { kind: "at", minute: hour * 60 + rest, days: days() } });
            }}
          />
          <span class="days">
            <For each={DAYS}>
              {(name, day) => (
                <button
                  type="button"
                  aria-pressed={days().includes(day())}
                  onClick={() => toggleDay(day())}
                >
                  {name}
                </button>
              )}
            </For>
          </span>
        </Show>
      </div>
      <Show when={schedule()}>
        <label class="option">
          <input
            type="checkbox"
            checked={draft().sameSession}
            onChange={(event) => change({ sameSession: event.currentTarget.checked })}
          />
          {t("sameSession")}
        </label>
        <p class="faint">{t("scheduleNote")}</p>
      </Show>
      <div class="buttons">
        <button type="submit" class="primary">
          {t("save")}
        </button>
        <button type="button" onClick={props.onDone}>
          {t("cancel")}
        </button>
      </div>
    </form>
  );
}

export function Prompts(props: { project?: string; onDone: () => void }) {
  const [editing, setEditing] = createSignal<Prompt | null>(null);
  const fresh = (): Prompt => ({
    id: "",
    name: "",
    text: "",
    project: props.project ?? null,
    schedule: null,
    sameSession: false,
    next: null,
    missed: null,
    session: null,
    problem: null,
  });
  const remove = (prompt: Prompt) => {
    const back = () => setDialog({ kind: "prompts", project: props.project });
    setDialog({
      kind: "confirm",
      title: t("deleteAsk", { name: prompt.name }),
      note: t("promptDeleteNote"),
      action: t("delete"),
      run: () => {
        void attempt({ call: "removePrompt", prompt: prompt.id });
        back();
      },
    });
  };
  return (
    <Modal label={t("prompts")} class="page" onClose={props.onDone}>
      <header>
        <h2>{t("prompts")}</h2>
        <span class="space" />
        <Show when={!editing()}>
          <button type="button" class="primary" onClick={() => setEditing(fresh())}>
            {t("newPrompt")}
          </button>
        </Show>
      </header>
      <Show
        when={editing()}
        keyed
        fallback={
          <div class="page-body">
            <p class="faint">{t("promptsNote")}</p>
            <For each={state.prompts}>
              {(prompt) => (
                <div class="fact prompt">
                  <span class="fact-label" dir="auto">
                    {prompt.name}
                  </span>
                  <span class="fact-value" dir="auto">
                    {project(prompt.project)?.name ?? t("inEveryProject")}
                  </span>
                  <span class="buttons">
                    <Show when={prompt.project}>
                      <button
                        type="button"
                        onClick={() => {
                          props.onDone();
                          void runPrompt(prompt.id);
                        }}
                      >
                        {t("runNow")}
                      </button>
                    </Show>
                    <button type="button" onClick={() => setEditing({ ...prompt })}>
                      {t("edit")}
                    </button>
                    <button type="button" onClick={() => remove(prompt)}>
                      {t("delete")}
                    </button>
                  </span>
                  <span class="fact-note" dir="auto">
                    <Show when={prompt.schedule} fallback={prompt.text.split("\n")[0]}>
                      {(schedule) => (
                        <>
                          {scheduleText(schedule())}
                          {prompt.next === null
                            ? ""
                            : ` · ${t("runsNext", { time: when.format(prompt.next) })}`}
                        </>
                      )}
                    </Show>
                  </span>
                </div>
              )}
            </For>
          </div>
        }
      >
        {(prompt) => <PromptForm prompt={prompt} onDone={() => setEditing(null)} />}
      </Show>
    </Modal>
  );
}

/** What needs the user and is not a question of Claude. */
export const otherNeeds = () => missedPrompts().length + (state.desktop?.paused ? 1 : 0);
export const missedPrompts = () => state.prompts.filter((prompt) => prompt.missed !== null);

/** Reports a run that did not happen, in the list of what needs the user. */
export function MissedCard(props: { prompt: Prompt }) {
  return (
    <article class="card missed" tabindex="0">
      <p class="card-from">
        <b dir="auto">{project(props.prompt.project)?.name}</b>
        <span class="target" dir="auto">
          {props.prompt.name}
        </span>
      </p>
      <p class="card-what">{t("missed")}</p>
      <p class="faint" dir="auto">
        {props.prompt.problem ?? t("missedAt", { time: when.format(props.prompt.missed ?? 0) })}
      </p>
      <div class="buttons">
        <button type="button" class="primary" onClick={() => void runPrompt(props.prompt.id)}>
          {t("runNow")}
        </button>
        <button
          type="button"
          onClick={() => void attempt({ call: "skipPrompt", prompt: props.prompt.id })}
        >
          {t("skip")}
        </button>
      </div>
    </article>
  );
}

// ----- use of this PC -----

/** Says that a session waits because the user took the mouse. */
export function DesktopCard() {
  const user = () => session(state.desktop?.session);
  return (
    <Show when={state.desktop?.paused && user()}>
      {(user) => (
        <article class="card" tabindex="0">
          <p class="card-from">
            <b dir="auto">{project(user().project)?.name}</b>
            <span class="target" dir="auto">
              {sessionTitle(user())}
            </span>
          </p>
          <p class="card-what">{t("desktopPaused")}</p>
          <p class="faint">{t("desktopPausedNote")}</p>
          <div class="buttons">
            <button
              type="button"
              class="primary"
              onClick={() => void attempt({ call: "continueDesktop" })}
            >
              {t("goOn")}
            </button>
            <button
              type="button"
              onClick={() => void attempt({ call: "interrupt", session: user().id })}
            >
              {t("stop")}
            </button>
          </div>
        </article>
      )}
    </Show>
  );
}

// ----- one message to several projects -----

export function Broadcast(props: { onDone: () => void }) {
  const [text, setText] = createSignal("");
  const [chosen, setChosen] = createSignal<string[]>([]);
  const [busy, setBusy] = createSignal(false);
  const offered = createMemo(() => shownProjects().filter((project) => project.trusted));
  /** The session of a project that was used last. */
  const targetOf = (id: string) =>
    state.sessions
      .filter((session) => session.project === id)
      .toSorted((a, b) => b.since - a.since)[0];
  const toggle = (id: string) =>
    setChosen((all) => (all.includes(id) ? all.filter((other) => other !== id) : [...all, id]));
  const everything = () => chosen().length === offered().length;
  const sendTo = async (id: string) => {
    const open = { call: "openSession", project: id, saved: null } as const;
    const target = targetOf(id)?.id ?? (await attempt<string>(open));
    if (!target) return false;
    const sent = await attempt({ call: "send", session: target, text: text(), images: [] });
    return sent !== undefined;
  };
  const send = async (event: SubmitEvent) => {
    event.preventDefault();
    if (!text().trim() || !chosen().length || busy()) return;
    setBusy(true);
    const results = await Promise.all(chosen().map(sendTo));
    setBusy(false);
    toast(t("sentTo", { n: results.filter(Boolean).length }));
    // Those that failed stay chosen, so that it can be tried again.
    const failed = chosen().filter((_, index) => !results[index]);
    setChosen(failed);
    if (!failed.length) props.onDone();
  };
  return (
    <Modal label={t("broadcast")} class="page" onClose={props.onDone}>
      <header>
        <h2>{t("broadcast")}</h2>
      </header>
      <form class="page-body prompt-form" onSubmit={(event) => void send(event)}>
        <textarea
          dir="auto"
          rows="5"
          autofocus
          placeholder={t("message")}
          aria-label={t("message")}
          onInput={(event) => setText(event.currentTarget.value)}
        />
        <p class="faint">{t("broadcastNote")}</p>
        <div>
          <label class="option">
            <input
              type="checkbox"
              checked={everything()}
              onChange={() => setChosen(everything() ? [] : offered().map(({ id }) => id))}
            />
            {t("allProjects")}
          </label>
          <For each={offered()}>
            {(project) => (
              <label class="option">
                <input
                  type="checkbox"
                  checked={chosen().includes(project.id)}
                  onChange={() => toggle(project.id)}
                />
                <span dir="auto">
                  {project.name}
                  <span class="menu-note">
                    {targetOf(project.id) ? sessionTitle(targetOf(project.id)) : t("toNewSession")}
                  </span>
                </span>
              </label>
            )}
          </For>
        </div>
        <div class="buttons">
          <button type="submit" class="primary" disabled={!text().trim() || !chosen().length || busy()}>
            {t("sendTo", { n: chosen().map((id) => project(id)?.name).join(", ") || "…" })}
          </button>
        </div>
      </form>
    </Modal>
  );
}

/** What the right button offers for a session in the list. */
export const sessionMenu = (id: string, close: () => void): MenuItem[] => [
  { label: t("openBeside"), run: () => showSession(id, "beside") },
  { label: `${t("rename")}…`, run: () => setDialog({ kind: "rename", session: id }) },
  { label: t("archive"), run: () => archiveSession(id) },
  { label: t("closeSession"), run: close },
];
