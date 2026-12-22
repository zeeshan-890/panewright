// Dialogs about one session: its information screens, background work, going back, renaming.
import { openUrl } from "@tauri-apps/plugin-opener";
import { For, Match, Show, Switch, createMemo, createResource, createSignal, onCleanup } from "solid-js";

import { composeIn, openTerminal, showSession } from "./actions";
import type { Act } from "./generated/Act";
import type { Done } from "./generated/Done";
import type { Page } from "./generated/Page";
import type { RewindPreview } from "./generated/RewindPreview";
import type { Row } from "./generated/Row";
import type { Sharing } from "./generated/Sharing";
import type { Topic } from "./generated/Topic";
import { Modal, Picker } from "./parts";
import {
  type Theme,
  attempt,
  call,
  chooseProjectTheme,
  conversations,
  projectThemes,
  saveLayout,
  session,
  sessionTitle,
  setDialog,
  setTheme,
  state,
  theme,
  toast,
} from "./store";
import { agentsIn } from "./tools";
import { type Key, type Language, THEME_NAMES, language, plain, said, setLanguage, t } from "./text";
import { setVoiceName, speak, voiceName, voices } from "./voice";

const TITLES: Record<Topic, Key> = {
  context: "contextUse",
  usage: "usage",
  status: "status",
  mcp: "mcp",
  hooks: "hooks",
  permissions: "permissions",
  instructions: "instructions",
  memory: "memory",
  styles: "styles",
  skills: "skills",
  agents: "agents",
  plugins: "plugins",
  chrome: "chrome",
  sandbox: "sandbox",
  settings: "settings",
};

const actName = (act: Act): Key => {
  switch (act.act) {
    case "mcp":
    case "plugin":
      return `act_${act.what}`;
    case "share":
      return "sharing";
    case "style":
      return "act_use";
    case "removeRule":
    case "addRule":
      return "remove";
    case "openPath":
      return "act_open";
    case "stopTask":
      return "stop";
    case "taskOutput":
      return "output";
    case "remote":
      return "remote";
  }
};
/** These are asked twice: they remove something, or bring in someone else's code. */
const isSerious = (act: Act) =>
  act.act === "removeRule" ||
  (act.act === "plugin" && ["install", "uninstall"].includes(act.what)) ||
  (act.act === "mcp" && act.what === "signOut");

/** Does something to a session and opens the address it returns, if any. */
async function perform(id: string, act: Act): Promise<Done | undefined> {
  const done = await attempt<Done>({ call: "act", session: id, act });
  if (done?.url && /^https?:\/\//.test(done.url)) {
    await openUrl(done.url);
    toast(t("openedBrowser"));
  }
  return done;
}

function ActButton(props: { act: Act; busy: boolean; run: (act: Act) => void }) {
  const [sure, setSure] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  const click = () => {
    if (isSerious(props.act) && !sure()) {
      setSure(true);
      timer = setTimeout(() => setSure(false), 4000);
      return;
    }
    setSure(false);
    props.run(props.act);
  };
  return (
    <button type="button" classList={{ danger: sure() }} disabled={props.busy} onClick={click}>
      {t(sure() ? "sure" : actName(props.act))}
    </button>
  );
}

function Fact(props: { row: Row; busy: boolean; run: (act: Act) => void }) {
  const isLink = () => /^https:\/\//.test(props.row.value);
  const value = () => {
    const text = props.row.value;
    return text.startsWith("@") ? said(text) : plain(text);
  };
  const note = () => {
    const text = props.row.note;
    const time = /^\d{4}-\d\d-\d\dT/.test(text) ? Date.parse(text) : Number.NaN;
    if (Number.isNaN(time)) return plain(text);
    const format = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
    return t("resets", { n: format.format(time) });
  };
  return (
    <div class="fact" classList={{ chosen: props.row.chosen }}>
      <span class="fact-label" dir="auto">
        {said(props.row.label)}
      </span>
      <Show
        when={isLink()}
        fallback={
          <span class="fact-value" data-state={props.row.value} dir="auto">
            {value()}
          </span>
        }
      >
        <button type="button" class="link fact-value" onClick={() => void openUrl(props.row.value)}>
          {t("act_open")}
        </button>
      </Show>
      <Show when={props.row.sharing}>
        <select
          aria-label={t("sharing")}
          title={t("sharingNote")}
          disabled={props.busy}
          onChange={(event) => {
            const sharing = event.currentTarget.value as Sharing;
            props.run({ act: "share", server: props.row.label, sharing });
          }}
        >
          <For each={["all", "project", "session", "native"] as const}>
            {(level) => (
              <option value={level} selected={level === props.row.sharing}>
                {t(`share_${level}`)}
              </option>
            )}
          </For>
        </select>
      </Show>
      <Show when={props.row.acts.length}>
        <span class="buttons">
          <For each={props.row.acts}>
            {(act) => <ActButton act={act} busy={props.busy} run={props.run} />}
          </For>
        </span>
      </Show>
      <Show when={props.row.part !== null}>
        <span class="meter" classList={{ high: (props.row.part ?? 0) >= 80 }}>
          <span style={{ width: `${Math.min(100, Math.max(0.5, props.row.part ?? 0))}%` }} />
        </span>
      </Show>
      <Show when={props.row.note}>
        <span class="fact-note" dir="auto">
          {note()}
        </span>
      </Show>
    </div>
  );
}

function AddRule(props: { busy: boolean; run: (act: Act) => void }) {
  let form!: HTMLFormElement;
  const add = (event: SubmitEvent) => {
    event.preventDefault();
    const data = new FormData(form);
    const value = (name: string) => String(data.get(name) ?? "").trim();
    if (!value("rule")) return;
    const { rule, behavior, scope } = {
      rule: value("rule"),
      behavior: value("behavior"),
      scope: value("scope"),
    };
    props.run({ act: "addRule", rule, behavior, scope });
  };
  return (
    <form ref={form} class="add-rule" onSubmit={add}>
      <input type="text" name="rule" dir="ltr" placeholder="Bash(npm test:*)" aria-label={t("rule")} />
      <select name="behavior" aria-label={t("behavior")}>
        <option value="allow">{t("rule_allow")}</option>
        <option value="ask">{t("rule_ask")}</option>
        <option value="deny">{t("rule_deny")}</option>
      </select>
      <select name="scope" aria-label={t("scope")}>
        <option value="localSettings">{t("localSettings")}</option>
        <option value="projectSettings">{t("projectSettings")}</option>
        <option value="userSettings">{t("userSettings")}</option>
      </select>
      <button type="submit" class="primary" disabled={props.busy}>
        {t("addRule")}
      </button>
    </form>
  );
}

function Preferences() {
  const choose = (label: string, value: string, options: [string, string][], set: (value: string) => void) => (
    <label class="fact">
      <span class="fact-label">{label}</span>
      <select onChange={(event) => set(event.currentTarget.value)}>
        <For each={options}>
          {([id, name]) => (
            <option value={id} selected={id === value}>
              {name}
            </option>
          )}
        </For>
      </select>
    </label>
  );
  return (
    <section>
      <div class="fact-block">
        <span class="fact-label">{t("theme")}</span>
        <div class="themes" role="radiogroup" aria-label={t("theme")}>
          <For each={[["system", t("followWindows")], ...Object.entries(THEME_NAMES).map(([name, key]) => [name, t(key)])]}>
            {([name, label]) => (
              <button
                type="button"
                role="radio"
                class="theme-card"
                classList={{ chosen: theme() === name }}
                aria-checked={theme() === name}
                onClick={() => {
                  setTheme(name as Theme);
                  saveLayout();
                }}
              >
                <span class="swatch" data-theme={name === "system" ? undefined : name}>
                  <i class="bar" />
                  <i class="line1" />
                  <i class="line2" />
                </span>
                <span>{label}</span>
              </button>
            )}
          </For>
        </div>
      </div>
      {choose(
        t("language"),
        language(),
        [
          ["en", "English"],
          ["ur", "اردو"],
        ],
        (value) => {
          setLanguage(value as Language);
          saveLayout();
        },
      )}
      {choose(
        t("voice"),
        voiceName(),
        [["", t("automatic")], ...voices().map((voice): [string, string] => [voice.name, voice.name])],
        (value) => {
          setVoiceName(value);
          speak(t("voiceSample"));
        },
      )}
      <div class="fact">
        <span class="fact-label">{t("shortcuts")}</span>
        <button type="button" onClick={() => setDialog({ kind: "shortcuts" })}>
          {t("change")}
        </button>
      </div>
    </section>
  );
}

export function PageDialog(props: { session: string; topic: Topic; onDone: () => void }) {
  const [search, setSearch] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  // The catalogue of plugins is searched by the host, because it is too long to send.
  const [asked, setAsked] = createSignal("");
  const [page, { refetch }] = createResource(asked, (search) =>
    call<Page>({ call: "page", session: props.session, topic: props.topic, search }),
  );
  let waiting: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(waiting));
  const type = (text: string) => {
    setSearch(text);
    if (props.topic !== "plugins") return;
    clearTimeout(waiting);
    waiting = setTimeout(() => setAsked(text), 250);
  };
  const run = async (act: Act) => {
    setBusy(true);
    const done = await perform(props.session, act);
    if (done && act.act !== "openPath") await refetch();
    setBusy(false);
  };
  const sections = () => {
    // While new facts are fetched, the old ones stay.
    const all = page.state === "errored" ? [] : (page.latest?.sections ?? []);
    const words = search().toLowerCase().split(/\s+/).filter(Boolean);
    if (props.topic === "plugins" || !words.length) return all;
    const fits = (row: Row) => {
      const text = `${said(row.label)} ${said(row.value)} ${row.note}`.toLowerCase();
      return words.every((word) => text.includes(word));
    };
    return all
      .map((section) => ({ ...section, rows: section.rows.filter(fits) }))
      .filter((section) => section.rows.length);
  };
  const count = () => page.latest?.sections.reduce((sum, section) => sum + section.rows.length, 0) ?? 0;
  const current = () => session(props.session);

  return (
    <Modal label={t(TITLES[props.topic])} class="page" onClose={props.onDone}>
      <header>
        <h2>{t(TITLES[props.topic])}</h2>
        <span class="faint target" dir="auto">
          {props.topic === "settings" ? "" : sessionTitle(current())}
        </span>
        <Show when={props.topic === "plugins" || count() > 12}>
          <input
            type="text"
            dir="auto"
            placeholder={t("search")}
            aria-label={t("search")}
            onInput={(event) => type(event.currentTarget.value)}
          />
        </Show>
      </header>
      <Show when={props.topic === "permissions"}>
        <AddRule busy={busy()} run={(act) => void run(act)} />
      </Show>
      <div class="page-body" aria-busy={page.loading || busy()}>
        <Show when={page.loading || busy()}>
          <div class="progress" />
        </Show>
        <Show when={props.topic === "settings"}>
          <Preferences />
        </Show>
        <Show when={props.topic === "chrome"}>
          <label class="fact">
            <span class="fact-label">{t("chromeUse")}</span>
            <input
              type="checkbox"
              checked={current()?.chrome}
              onChange={(event) => {
                const on = event.currentTarget.checked;
                void attempt({ call: "setChrome", session: props.session, on });
              }}
            />
            <span class="fact-note">{t("chromeUseNote")}</span>
          </label>
        </Show>
        <Show when={page.state === "errored"}>
          <p class="empty error" dir="auto">
            {String(page.error)}
          </p>
        </Show>
        <Show when={page.state === "pending"}>
          <p class="empty">{t("loading")}</p>
        </Show>
        <Show when={page.state === "ready" && !sections().length}>
          <p class="empty">{t(search() ? "noResults" : "nothingHere")}</p>
        </Show>
        <For each={sections()}>
          {(section) => (
            <section>
              <Show when={section.title}>
                <h3 dir="auto">{said(section.title)}</h3>
              </Show>
              <For each={section.rows}>
                {(row) => <Fact row={row} busy={busy()} run={(act) => void run(act)} />}
              </For>
            </section>
          )}
        </For>
      </div>
      <footer class="buttons">
        <Show when={props.topic === "context"}>
          <button
            type="button"
            class="primary"
            onClick={() => {
              props.onDone();
              void attempt({ call: "send", session: props.session, text: "/compact", images: [] });
            }}
          >
            {t("compact")}
          </button>
        </Show>
        <Show when={props.topic === "status" || props.topic === "usage"}>
          <button type="button" onClick={() => void openTerminal(props.session, true)}>
            {t("signIn")}
          </button>
        </Show>
        <button type="button" disabled={page.loading || busy()} onClick={() => void refetch()}>
          {t("refresh")}
        </button>
        <button type="button" onClick={props.onDone}>
          {t("close")}
        </button>
      </footer>
    </Modal>
  );
}

/** Picks a theme for one project; the others keep following the window. */
export function ProjectTheme(props: { project: string; onDone: () => void }) {
  const name = () => state.projects.find(({ id }) => id === props.project)?.name ?? "";
  const choices: [Theme | null, string][] = [
    [null, t("themeInherit")],
    ...(Object.entries(THEME_NAMES) as [Theme, Key][]).map(([id, key]): [Theme, string] => [id, t(key)]),
  ];
  return (
    <Picker
      label={t("themeForProjectNamed", { name: name() })}
      items={choices.map(([id, label]) => ({
        label,
        note: (projectThemes()[props.project] ?? null) === id ? "✓" : undefined,
        run: () => chooseProjectTheme(props.project, id),
      }))}
      onDone={props.onDone}
    />
  );
}

export function TasksDialog(props: { session: string; onDone: () => void }) {
  const tasks = () => session(props.session)?.tasks ?? [];
  const agents = createMemo(() => agentsIn(conversations[props.session]?.items));
  const [output, setOutput] = createSignal<{ task: string; text: string } | null>(null);
  const [busy, setBusy] = createSignal(false);
  const run = async (act: Act) => {
    setBusy(true);
    const done = await perform(props.session, act);
    if (act.act === "taskOutput" && done) {
      setOutput({ task: act.task, text: plain(done.text ?? "").trimEnd() || t("noOutput") });
    }
    setBusy(false);
  };
  const kind = (name: string): Key =>
    name.includes("agent") ? "taskAgent" : name.includes("workflow") ? "taskWorkflow" : "taskCommand";
  return (
    <Modal label={t("tasks")} class="page" onClose={props.onDone}>
      <header>
        <h2>{t("tasks")}</h2>
      </header>
      <div class="page-body">
        <Show when={agents().length}>
          <h3 class="group">{t("agentsHere")}</h3>
          <For each={agents()}>
            {(agent) => (
              <div class="fact">
                <span class="fact-label" dir="auto">
                  {plain(agent.title)}
                </span>
                <span class="fact-value">
                  <span class={`dot ${agent.state === "working" ? "active" : agent.state === "failed" ? "failed" : "done"}`} />{" "}
                  {t(agent.state === "working" ? "agentWorking" : agent.state === "failed" ? "agentFailed" : "agentDone")}
                </span>
              </div>
            )}
          </For>
        </Show>
        <For each={tasks()} fallback={<Show when={!agents().length}><p class="empty">{t("noTasks")}</p></Show>}>
          {(task) => (
            <>
              <div class="fact">
                <span class="fact-label" dir="auto">
                  {plain(task.title) || task.id}
                </span>
                <span class="fact-value">{t(kind(task.kind))}</span>
                <span class="buttons">
                  <Show when={kind(task.kind) === "taskCommand"}>
                    <ActButton act={{ act: "taskOutput", task: task.id }} busy={busy()} run={(act) => void run(act)} />
                  </Show>
                  <ActButton act={{ act: "stopTask", task: task.id }} busy={busy()} run={(act) => void run(act)} />
                </span>
              </div>
              <Show when={output()?.task === task.id}>
                <pre class="output" dir="ltr">
                  {output()?.text}
                </pre>
              </Show>
            </>
          )}
        </For>
      </div>
      <footer class="buttons">
        <button type="button" onClick={props.onDone}>
          {t("close")}
        </button>
      </footer>
    </Modal>
  );
}

/** Lists the user's messages, newest first, to choose where to go back to. */
export function RewindPicker(props: { session: string; onDone: () => void }) {
  const rows = () => {
    const known = conversations[props.session];
    return [...(known?.older ?? []), ...(known?.items ?? [])].flatMap(({ body }) =>
      body.kind === "user" && body.id ? [{ id: body.id, text: body.text }] : [],
    );
  };
  return (
    <Picker
      label={t("rewindTo")}
      empty={t("noMessages")}
      onDone={props.onDone}
      items={rows()
        .toReversed()
        .map(({ id, text }) => ({
          label: text.split("\n", 1)[0] || t("image"),
          run: () => setDialog({ kind: "rewind", session: props.session, message: id, text }),
        }))}
    />
  );
}

export function RewindDialog(props: {
  session: string;
  message: string;
  text: string;
  onDone: () => void;
}) {
  const [preview] = createResource(() =>
    call<RewindPreview>({ call: "previewRewind", session: props.session, message: props.message }),
  );
  const known = () => (preview.state === "ready" ? preview() : undefined);
  const changes = () => !!known()?.files && (known()?.changed.length ?? 0) > 0;
  const [busy, setBusy] = createSignal(false);
  const go = async (files: boolean, conversation: boolean) => {
    setBusy(true);
    const { session, message } = props;
    const done = await attempt({ call: "rewind", session, message, files, conversation });
    setBusy(false);
    if (done === undefined) return;
    props.onDone();
    // The message comes back to be changed and sent again.
    if (conversation) composeIn(session, props.text);
    toast(t(files ? "filesRestored" : "wentBack"));
  };
  const branch = async () => {
    setBusy(true);
    const { session, message } = props;
    const id = await attempt<string>({ call: "branch", session, message });
    setBusy(false);
    if (!id) return;
    props.onDone();
    showSession(id, "beside");
    setTimeout(() => composeIn(id, props.text), 300);
  };
  return (
    <Modal label={t("rewind")} class="question" onClose={props.onDone}>
      <h2>{t("rewindTitle")}</h2>
      <p class="quote" dir="auto">
        {props.text.slice(0, 300)}
      </p>
      <Switch>
        <Match when={preview.state === "errored"}>
          <p dir="auto">{String(preview.error)}</p>
        </Match>
        <Match when={!known()}>
          <p>{t("loading")}</p>
        </Match>
        <Match when={changes()}>
          <p>
            {t("rewindFiles", { n: known()?.changed.length ?? 0 })}{" "}
            <span class="counts" dir="ltr">
              <span class="added">+{known()?.added}</span>
              <span class="removed">−{known()?.removed}</span>
            </span>
          </p>
          <pre class="output" dir="ltr">
            {known()?.changed.map(plain).join("\n")}
          </pre>
          <p class="faint">{t("rewindLimits")}</p>
        </Match>
        <Match when={true}>
          <p>{t("rewindNoFiles")}</p>
        </Match>
      </Switch>
      <div class="buttons">
        <Show when={changes()}>
          <button type="button" class="danger" disabled={busy()} onClick={() => void go(true, true)}>
            {t("rewindBoth")}
          </button>
          <button type="button" class="danger" disabled={busy()} onClick={() => void go(true, false)}>
            {t("rewindOnlyFiles")}
          </button>
        </Show>
        <button type="button" class="primary" disabled={busy()} onClick={() => void go(false, true)}>
          {t("rewindOnlyChat")}
        </button>
        <button type="button" disabled={busy()} onClick={() => void branch()}>
          {t("branch")}
        </button>
        <button type="button" autofocus onClick={props.onDone}>
          {t("cancel")}
        </button>
      </div>
    </Modal>
  );
}

export function RenameDialog(props: { session: string; onDone: () => void }) {
  let input!: HTMLInputElement;
  const save = (event: SubmitEvent) => {
    event.preventDefault();
    const title = input.value.trim();
    props.onDone();
    if (title) void attempt({ call: "rename", session: props.session, title });
  };
  return (
    <Modal label={t("rename")} class="question" onClose={props.onDone}>
      <h2>{t("rename")}</h2>
      <form onSubmit={save} class="rename">
        <input
          ref={input}
          type="text"
          dir="auto"
          autofocus
          maxlength="200"
          value={session(props.session)?.title ?? ""}
          aria-label={t("rename")}
          onFocus={(event) => event.currentTarget.select()}
        />
        <div class="buttons">
          <button type="submit" class="primary">
            {t("rename")}
          </button>
          <button type="button" onClick={props.onDone}>
            {t("cancel")}
          </button>
        </div>
      </form>
    </Modal>
  );
}
