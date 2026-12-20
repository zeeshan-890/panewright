// The line above a conversation: its name, the other conversations of the folder and a new one.
import { For, Show, createMemo, createSignal, createUniqueId } from "solid-js";

import { newSession, showSession } from "./actions";
import type { SavedSession } from "./generated/SavedSession";
import type { Session } from "./generated/Session";
import { Icon, IconButton, Mark } from "./parts";
import { attempt, project, sessionTitle, setDialog, state } from "./store";
import { type Key, language, t } from "./text";

const DAY = 24 * 3600 * 1000;
function ageOf(time: number): Key {
  const midnight = new Date().setHours(0, 0, 0, 0);
  if (time >= midnight) return "today";
  if (time >= midnight - DAY) return "yesterday";
  return time >= midnight - 6 * DAY ? "thisWeek" : "older";
}
const clockOf = (time: number) =>
  new Intl.DateTimeFormat(
    language(),
    time >= new Date().setHours(0, 0, 0, 0)
      ? { hour: "numeric", minute: "2-digit" }
      : { month: "short", day: "numeric" },
  ).format(time);

/** Most saved conversations listed at once. Searching reaches the others. */
const SHOWN = 100;

function History(props: { session: Session; pane: string }) {
  const id = createUniqueId();
  const [saved, setSaved] = createSignal<SavedSession[] | null>(null);
  const [open, setOpen] = createSignal(false);
  const [search, setSearch] = createSignal("");
  const [all, setAll] = createSignal(false);
  let button!: HTMLButtonElement;
  let box!: HTMLDivElement;
  let field: HTMLInputElement | undefined;

  const load = async () => {
    setSearch("");
    const found = await attempt<SavedSession[]>({ call: "listSaved", project: props.session.project });
    setSaved(found ?? []);
  };
  const toggled = (event: ToggleEvent) => {
    const opened = event.newState === "open";
    setOpen(opened);
    if (!opened) return;
    const at = button.getBoundingClientRect();
    box.style.top = `${at.bottom + 4}px`;
    box.style.left = `${Math.max(8, Math.min(at.right - box.offsetWidth, innerWidth - box.offsetWidth - 8))}px`;
    queueMicrotask(() => field?.focus());
    void load();
  };

  const fits = (title: string) => title.toLowerCase().includes(search().trim().toLowerCase());
  const running = createMemo(() =>
    state.sessions.filter((one) => one.project === props.session.project && fits(sessionTitle(one))),
  );
  const earlier = createMemo(() =>
    (saved() ?? [])
      .filter((one) => (all() || !one.archived) && fits(one.title || t("untitled")))
      .slice(0, SHOWN),
  );
  const archived = () => (saved() ?? []).filter((one) => one.archived).length;
  const archive = async (one: SavedSession) => {
    const on = !one.archived;
    if ((await attempt({ call: "archive", conversation: one.id, on })) === undefined) return;
    setSaved((list) => list?.map((other) => (other === one ? { ...one, archived: on } : other)) ?? null);
  };
  const choose = (run: () => void) => {
    box.hidePopover();
    run();
  };
  /** Up and down move between the rows, from the search field too. */
  const move = (event: KeyboardEvent) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    const rows = [...box.querySelectorAll<HTMLElement>(".history-row > button:first-child")];
    if (event.key === "Enter" && event.target === field) return rows[0]?.click();
    if (!step || !rows.length) return;
    event.preventDefault();
    const at = rows.indexOf(document.activeElement as HTMLElement);
    if (at + step < 0) return field?.focus();
    rows[Math.min(at + step, rows.length - 1)]?.focus();
  };

  return (
    <>
      <button
        ref={button}
        type="button"
        class="icon-button"
        title={t("savedConversations")}
        aria-label={t("savedConversations")}
        aria-expanded={open()}
        popovertarget={id}
      >
        <Icon name="history" />
      </button>
      <div ref={box} id={id} popover="auto" class="history" onToggle={(event) => toggled(event as ToggleEvent)} onKeyDown={move}>
        <Show when={open()}>
          <label class="history-search">
            <Icon name="search" />
            <input
              ref={field}
              type="text"
              dir="auto"
              placeholder={t("searchConversations")}
              aria-label={t("searchConversations")}
              value={search()}
              onInput={(event) => setSearch(event.currentTarget.value)}
            />
          </label>
          <div class="history-list">
            <Show when={running().length}>
              <div class="group">{t("openNow")}</div>
              <For each={running()}>
                {(one) => (
                  <div class="history-row" classList={{ here: one.id === props.session.id }}>
                    <button type="button" onClick={() => choose(() => showSession(one.id))}>
                      <Mark session={one} />
                      <span class="target" dir="auto">
                        {sessionTitle(one)}
                      </span>
                    </button>
                  </div>
                )}
              </For>
            </Show>
            <For each={earlier()}>
              {(one, index) => (
                <>
                  <Show when={index() === 0 || ageOf(one.modified) !== ageOf(earlier()[index() - 1]!.modified)}>
                    <div class="group">{t(ageOf(one.modified))}</div>
                  </Show>
                  <div class="history-row">
                    <button
                      type="button"
                      onClick={() => choose(() => void newSession(props.session.project, one.id, props.pane))}
                    >
                      <Icon name="chat" />
                      <span class="target" dir="auto">
                        {one.title || t("untitled")}
                      </span>
                      <span class="faint">{clockOf(one.modified)}</span>
                    </button>
                    <IconButton
                      icon={one.archived ? "undo" : "archive"}
                      label={t(one.archived ? "unarchive" : "archive")}
                      onClick={() => void archive(one)}
                    />
                  </div>
                </>
              )}
            </For>
            <Show when={!saved()}>
              <p class="empty">{t("loading")}</p>
            </Show>
            <Show when={saved() && !earlier().length && !running().length}>
              <p class="empty">{t("noResults")}</p>
            </Show>
            <Show when={!all() && archived()}>
              <button type="button" class="link" onClick={() => setAll(true)}>
                {t("showArchived", { n: archived() })}
              </button>
            </Show>
          </div>
        </Show>
      </div>
    </>
  );
}

/** What an empty conversation shows: where it is, and the last ones of this folder. */
export function Welcome(props: { session: Session }) {
  const [recent, setRecent] = createSignal<SavedSession[]>([]);
  const folder = () => project(props.session.project);
  void attempt<SavedSession[]>({ call: "listSaved", project: props.session.project }).then((found) =>
    setRecent((found ?? []).filter((one) => !one.archived).slice(0, 4)),
  );
  return (
    <div class="hello">
      <Icon name="spark" />
      <h2 dir="auto">{t("helloTitle", { n: folder()?.name ?? "" })}</h2>
      <p class="faint" dir="auto">
        {t("emptyChat")}
      </p>
      <p class="path faint" dir="ltr">
        {folder()?.folder}
      </p>
      <Show when={recent().length}>
        <div class="hello-recent">
          <div class="group">{t("recentHere")}</div>
          <For each={recent()}>
            {(one) => (
              <button type="button" onClick={() => void newSession(props.session.project, one.id)}>
                <Icon name="chat" />
                <span class="target" dir="auto">
                  {one.title || t("untitled")}
                </span>
                <span class="faint">{clockOf(one.modified)}</span>
              </button>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

export function ChatHead(props: { session: Session; pane: string }) {
  return (
    <div class="chat-head">
      <button
        type="button"
        class="chat-name"
        title={t("rename")}
        onClick={() => setDialog({ kind: "rename", session: props.session.id })}
      >
        <span class="target" dir="auto">
          {sessionTitle(props.session)}
        </span>
        <Icon name="edit" />
      </button>
      <span class="space" />
      <History session={props.session} pane={props.pane} />
      <IconButton
        icon="plus"
        label={`${t("newSession")}: ${project(props.session.project)?.name ?? ""}`}
        onClick={() => void newSession(props.session.project)}
      />
    </div>
  );
}
