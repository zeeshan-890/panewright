// One conversation.
import {
  For,
  Match,
  Show,
  Switch,
  createContext,
  createEffect,
  createMemo,
  createSignal,
  on,
  onCleanup,
  onMount,
  useContext,
} from "solid-js";
import { Portal } from "solid-js/web";

import { Welcome } from "./Conversations";
import { Markdown, openFrom } from "./Markdown";
import { branchFrom, copyText } from "./actions";
import type { Body } from "./generated/Body";
import type { Item } from "./generated/Item";
import type { Session } from "./generated/Session";
import { Icon, IconButton, Menu } from "./parts";
import { attempt, call, conversations, loadEarlier, messagesOnly, session, setDialog, toast } from "./store";
import { elapsed, language, plain, said, t } from "./text";
import {
  ToolInput,
  ToolOutput,
  Todos,
  asInput,
  changeCount,
  changesOf,
  todosOf,
  toolKind,
  toolName,
  toolFile,
  toolTarget,
  word,
} from "./tools";

/** The session whose rows are shown. */
const Owner = createContext("");

/**
 * Only a session at work has anything still going. A call that never got its
 * result would otherwise pulse, and repaint the window, for as long as it is shown.
 */
function useAtWork() {
  const id = useContext(Owner);
  return () => ["starting", "running", "needsYou", "background"].includes(session(id)?.phase ?? "");
}

type Of<K extends Body["kind"]> = Extract<Body, { kind: K }>;

/** The time of a row, seen while the pointer is on it. A tool call also tells how long it took. */
function Stamp(props: { item: Item }) {
  const show = (time: number, how: Intl.DateTimeFormatOptions) =>
    new Intl.DateTimeFormat(language(), how).format(time);
  const clock = (time: number) =>
    show(time, {
      ...(time < new Date().setHours(0, 0, 0, 0) && { month: "short", day: "numeric" }),
      hour: "numeric",
      minute: "2-digit",
    });
  const took = (at: number) => {
    const { ended } = props.item;
    if (ended === null) return "";
    const time = ended - at;
    if (time < 1000) return t("underSecond");
    const seconds = Math.floor(time / 1000) % 60;
    // Minutes alone are too rough for a command.
    return elapsed(time) + (time >= 60_000 && time < 3_600_000 && seconds ? ` ${seconds}s` : "");
  };
  return (
    <Show when={props.item.at}>
      {(at) => (
        <time
          class="stamp"
          dateTime={new Date(at()).toISOString()}
          title={[show(at(), { dateStyle: "full", timeStyle: "medium" }), took(at()) && t("took", { n: took(at()) })]
            .filter(Boolean)
            .join("\n")}
        >
          <Show when={took(at())}>
            <span class="took">{took(at())}</span>
          </Show>
          <span class="clock">{clock(at())}</span>
        </time>
      )}
    </Show>
  );
}

/** A command or agent that Claude waits for can be left to go on by itself. */
const CAN_BACKGROUND = new Set(["Bash", "PowerShell", "Agent", "Task"]);

function ToBackground(props: { tool: string }) {
  const session = useContext(Owner);
  const [busy, setBusy] = createSignal(false);
  const move = async () => {
    setBusy(true);
    const moved = await attempt<boolean>({ call: "moveToBackground", session, tool: props.tool });
    setBusy(false);
    if (moved === false) toast(t("notInBackground"), true);
  };
  return (
    <button type="button" class="link to-background" disabled={busy()} onClick={() => void move()}>
      <Icon name="fast" />
      {t("runInBackground")}
    </button>
  );
}

const PICTURE = /\.(png|jpe?g|gif|webp|bmp|ico|avif)$/i;
/** Pictures already fetched, newest last. A few small ones, so the memory stays low. */
const seen = new Map<string, string>();

/** A picture that Claude looked at: small in the row, large when clicked. */
function ToolPicture(props: { path: string }) {
  const [src, setSrc] = createSignal<string | undefined>(seen.get(props.path));
  const [big, setBig] = createSignal(false);
  const [actual, setActual] = createSignal(false);
  onMount(async () => {
    if (src() !== undefined) return;
    const data = await call<string>({ call: "readPicture", path: props.path }).catch(() => null);
    if (!data) return;
    seen.set(props.path, data);
    for (const old of seen.keys()) {
      if (seen.size <= 8) break;
      seen.delete(old);
    }
    setSrc(data);
  });
  const key = (event: KeyboardEvent) => event.key === "Escape" && setBig(false);
  createEffect(() => {
    if (!big()) return;
    window.addEventListener("keydown", key);
    onCleanup(() => window.removeEventListener("keydown", key));
  });
  return (
    <Show when={src()}>
      {(data) => (
        <>
          <button type="button" class="tool-picture" title={t("enlarge")} onClick={() => (setActual(false), setBig(true))}>
            <img src={data()} alt={plain(props.path)} />
          </button>
          <Show when={big()}>
            <Portal>
              <div class="picture-view" role="dialog" aria-modal="true" onClick={() => setBig(false)}>
                <img
                  classList={{ actual: actual() }}
                  src={data()}
                  alt={plain(props.path)}
                  title={t(actual() ? "fitScreen" : "actualSize")}
                  onClick={(event) => {
                    event.stopPropagation();
                    setActual(!actual());
                  }}
                />
              </div>
            </Portal>
          </Show>
        </>
      )}
    </Show>
  );
}

function ToolRow(props: { item: Item; body: Of<"tool">; inner: Item[] }) {
  const [open, setOpen] = createSignal(false);
  const atWork = useAtWork();
  const input = () => asInput(props.body.input);
  const todos = () => todosOf(props.body.name, input());
  const changes = createMemo(() => {
    const list = changesOf(props.body.name, input());
    return list && changeCount(list);
  });
  const count = () => props.body.output?.split("\n").length ?? 0;
  const state = () =>
    props.body.output === null ? (atWork() ? "active" : "") : props.body.failed ? "failed" : "done";
  // A command is read at a glance, so it stands open. Its output is asked for.
  const command = () => word(input().command);
  return (
    <div class="row tool">
      <button type="button" class="tool-head" aria-expanded={open()} onClick={() => setOpen(!open())}>
        <span class={`dot ${state()}`} />
        <i
          class={`icon tool-kind codicon codicon-${toolKind(props.body.name)[0]} hue-${toolKind(props.body.name)[1]}`}
          aria-hidden="true"
        />
        <b>{toolName(props.body.name)}</b>
        <span class="target" dir="auto">
          <Show when={toolFile(input())} fallback={toolTarget(input())}>
            {(path) => (
              <span
                class="file-link"
                title={plain(path())}
                onClick={(event) => {
                  event.stopPropagation();
                  openFrom(event.currentTarget, path());
                }}
              >
                {toolTarget(input())}
              </span>
            )}
          </Show>
        </span>
        <Show
          when={changes()}
          fallback={
            <Show when={count() > 1 && !command()}>
              <span class="faint">{t("lines", { n: count() })}</span>
            </Show>
          }
        >
          {(counts) => (
            <span class="counts" dir="ltr">
              <span class="added">+{counts().added}</span>
              <span class="removed">−{counts().removed}</span>
            </span>
          )}
        </Show>
        <Show when={command() && props.body.output === null}>
          <span class="pill">{t("commandRunning")}</span>
        </Show>
        <Stamp item={props.item} />
        <Icon name="chevron" />
      </button>
      <Show when={command()}>
        <div class="shell">
          <pre class="cmd" dir="ltr">{plain(command())}</pre>
          <Show when={props.body.output === null && atWork() && CAN_BACKGROUND.has(props.body.name)}>
            <div class="shell-foot">
              <ToBackground tool={props.body.id} />
            </div>
          </Show>
          <Show when={props.body.output !== null}>
            <div class="shell-foot">
              <span class="faint">{t("lines", { n: count() })}</span>
              <button type="button" class="link" onClick={() => setOpen(!open())}>
                {t(open() ? "hideOutput" : "showOutput")}
              </button>
            </div>
          </Show>
          <Show when={open() && props.body.output !== null}>
            <ToolOutput text={props.body.output ?? ""} failed={props.body.failed} />
          </Show>
        </div>
      </Show>
      <Show when={!command() && props.body.output === null && atWork() && CAN_BACKGROUND.has(props.body.name)}>
        <div class="agent-foot">
          <ToBackground tool={props.body.id} />
        </div>
      </Show>
      <Show when={props.body.name === "Read" && props.body.output !== null && !props.body.failed}>
        <Show when={toolFile(input())}>
          {(path) => (
            <Show when={PICTURE.test(path())}>
              <ToolPicture path={path()} />
            </Show>
          )}
        </Show>
      </Show>
      <Show when={todos()}>{(list) => <Todos list={list()} />}</Show>
      <Show when={open() && !command()}>
        <div class="tool-body">
          <Show when={!todos()}>
            <ToolInput name={props.body.name} input={input()} />
          </Show>
          <Show when={props.inner.length}>
            <div class="inner">
              <For each={props.inner}>{(item) => <Row item={item} inner={[]} />}</For>
            </div>
          </Show>
          <Show when={props.body.output !== null && (!changes() || props.body.failed)}>
            <ToolOutput text={props.body.output ?? ""} failed={props.body.failed} />
          </Show>
        </div>
      </Show>
    </div>
  );
}

function Thinking(props: { item: Item; body: Of<"thinking"> }) {
  const [open, setOpen] = createSignal(false);
  const atWork = useAtWork();
  return (
    <div class="row thinking">
      <button type="button" class="tool-head" aria-expanded={open()} onClick={() => setOpen(!open())}>
        <span class={`dot ${props.body.done || !atWork() ? "" : "active"}`} />
        <span>{t(props.body.done ? "thought" : "thinking")}</span>
        <Stamp item={props.item} />
        <Show when={props.body.text}>
          <Icon name="chevron" />
        </Show>
      </button>
      <Show when={open() && props.body.text}>
        <div class="tool-body">
          <Markdown text={props.body.text} />
        </div>
      </Show>
    </div>
  );
}

/** A long message of the user is folded, so that the conversation stays easy to go through. */
function Typed(props: { text: string }) {
  const [open, setOpen] = createSignal(false);
  const long = () => props.text.length > 320 || props.text.split("\n").length > 4;
  return (
    <>
      <div class="typed" classList={{ folded: long() && !open(), unfolded: long() && open() }}>
        {props.text}
      </div>
      <Show when={long()}>
        <button type="button" class="fold" aria-expanded={open()} onClick={() => setOpen(!open())}>
          {t(open() ? "showLess" : "showMore")}
        </button>
      </Show>
    </>
  );
}

function MessageMenu(props: { body: Of<"user"> }) {
  const session = useContext(Owner);
  return (
    <Menu
      label={t("more")}
      items={() => {
        const { id, text } = props.body;
        const copy = { label: t("copy"), run: () => void copyText(text) };
        if (!id) return [copy];
        return [
          {
            label: t("rewindHere"),
            note: t("rewindNote"),
            run: () => setDialog({ kind: "rewind", session, message: id, text }),
          },
          { label: t("branch"), note: t("branchNote"), run: () => void branchFrom(session, id, text) },
          copy,
        ];
      }}
    >
      <Icon name="more" />
    </Menu>
  );
}

function Row(props: { item: Item; inner: Item[] }) {
  const body = () => props.item.body;
  const is = <K extends Body["kind"]>(kind: K) => {
    const value = body();
    return value.kind === kind ? (value as Of<K>) : undefined;
  };
  return (
    <Switch>
      <Match when={is("user")}>
        {(body) => (
          <div class="row user">
            <Typed text={body().text} />
            <MessageMenu body={body()} />
            <Stamp item={props.item} />
            <Show when={body().images > 0}>
              <div class="faint">
                {body().images === 1 ? t("image") : t("images", { n: body().images })}
              </div>
            </Show>
          </div>
        )}
      </Match>
      <Match when={is("text")}>
        {(body) => (
          <Show when={body().text.trim()}>
            <div class="row text">
              <Markdown text={body().text} />
              <div class="row-foot">
                <IconButton icon="copy" label={t("copy")} class="copy" onClick={() => void copyText(body().text)} />
                <Stamp item={props.item} />
              </div>
            </div>
          </Show>
        )}
      </Match>
      <Match when={is("thinking")}>{(body) => <Thinking item={props.item} body={body()} />}</Match>
      <Match when={is("tool")}>{(body) => <ToolRow item={props.item} body={body()} inner={props.inner} />}</Match>
      <Match when={is("notice")}>
        {(body) => (
          <div class="row notice" classList={{ error: body().error }} dir="auto">
            {said(body().text)}
          </div>
        )}
      </Match>
    </Switch>
  );
}

export function Conversation(props: { session: Session }) {
  let scroller!: HTMLDivElement;
  let content!: HTMLDivElement;
  const [atEnd, setAtEnd] = createSignal(true);
  const [loading, setLoading] = createSignal(false);
  const conversation = () => conversations[props.session.id];

  // Rows of subagents are shown inside the tool call that started them.
  const group = (items: Item[] | undefined) => {
    const inner = new Map<string, Item[]>();
    const top: Item[] = [];
    for (const item of items ?? []) {
      if (item.parent === null) top.push(item);
      else if (inner.has(item.parent)) inner.get(item.parent)?.push(item);
      else inner.set(item.parent, [item]);
    }
    return { top, inner };
  };
  const older = createMemo(() => group(conversation()?.older));
  const recent = createMemo(() => group(conversation()?.items));
  const innerOf = (item: Item, groups: ReturnType<typeof group>) =>
    (item.body.kind === "tool" && groups.inner.get(item.body.id)) || [];

  // Rows that change size can move the view too. Only the user's own scrolling leaves the end.
  let size = "";
  const scrolled = () => {
    const { scrollHeight, scrollTop, clientHeight, clientWidth } = scroller;
    const now = `${scrollHeight} ${clientHeight} ${clientWidth}`;
    if (scrollHeight - scrollTop - clientHeight < 40) setAtEnd(true);
    else if (now === size) setAtEnd(false);
    size = now;
  };
  const toEnd = () => {
    scroller.scrollTop = scroller.scrollHeight;
    setAtEnd(true);
  };
  onMount(() => {
    const observer = new ResizeObserver(() => atEnd() && toEnd());
    observer.observe(content);
    observer.observe(scroller);
    onCleanup(() => observer.disconnect());
  });
  createEffect(on(() => props.session.id, toEnd));
  // Sending a message goes back to the newest, however far up the reading was.
  const sent = () => conversation()?.items.findLast((item) => item.body.kind === "user")?.seq;
  createEffect(on(sent, (seq, before) => seq !== undefined && seq !== before && toEnd(), { defer: true }));

  const earlier = async () => {
    setLoading(true);
    const height = scroller.scrollHeight;
    const top = scroller.scrollTop;
    await loadEarlier(props.session.id);
    setLoading(false);
    // Keep what the user was reading in place.
    scroller.scrollTop = top + scroller.scrollHeight - height;
  };

  return (
    <Owner.Provider value={props.session.id}>
    <div class="conversation">
      <div
        ref={scroller}
        class="scroller"
        tabindex="-1"
        onScroll={scrolled}
      >
        <div ref={content} class="rows" classList={{ "messages-only": messagesOnly() }}>
          <Show when={conversation()?.earlier != null}>
            <button type="button" class="link" disabled={loading()} onClick={() => void earlier()}>
              {t(loading() ? "loading" : "earlier")}
            </button>
          </Show>
          <For each={older().top}>{(item) => <Row item={item} inner={innerOf(item, older())} />}</For>
          <For each={recent().top}>
            {(item) => <Row item={item} inner={innerOf(item, recent())} />}
          </For>
          <Show when={conversation() && !recent().top.length && !older().top.length}>
            <Welcome session={props.session} />
          </Show>
        </div>
      </div>
      <Show when={!atEnd()}>
        <IconButton icon="end" label={t("toEnd")} class="to-end" onClick={toEnd} />
      </Show>
    </div>
    </Owner.Provider>
  );
}
