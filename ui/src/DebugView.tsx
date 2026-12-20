// The debugger in the sidebar, the bar with its buttons, and what programs write.
import { For, Index, type JSX, Match, Show, Switch, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";

import {
  act,
  activeFile,
  ask,
  askClaude,
  choose,
  clearConsole,
  configOf,
  configsOf,
  continueOrStart,
  editBreakpoint,
  evaluate,
  frame,
  install,
  isLive,
  isPaused,
  linesOf,
  loadConfigs,
  pickConfig,
  program,
  removeBreakpoint,
  round,
  setValue,
  showFrame,
  start,
  unwatch,
  watch,
  watches,
} from "./debug";
import { hint, keysOf } from "./keys";
import { folderOf, nameOf, onFiles, openFile, remembered, treeProject } from "./files";
import type { DebugSession } from "./generated/DebugSession";
import type { DebugValue } from "./generated/DebugValue";
import type { PauseOn } from "./generated/PauseOn";
import { Icon, IconButton, Menu, type MenuItem, openMenu } from "./parts";
import { copyText } from "./actions";
import { attempt, setDialog, state } from "./store";
import { type Key, memory, plain, t } from "./text";

const KNOWN = ["breakpoint", "step", "exception", "pause", "entry"];
function phaseText(now: DebugSession): string {
  if (now.phase === "paused") {
    const { reason } = now;
    return reason && KNOWN.includes(reason) ? t(`paused_${reason}` as Key) : t("paused");
  }
  if (now.phase === "ended") {
    const code = /^code (-?\d+)$/.exec(now.note ?? "")?.[1];
    return code ? t("endedCode", { code }) : t("ended");
  }
  return t(`debug_${now.phase}`);
}
/** The message of an error. An exit code is said elsewhere. */
const noteOf = (now: DebugSession | undefined) => (now?.note && !/^code -?\d+$/.test(now.note) ? now.note : undefined);

// ----- values -----

/** Values that are open, by their names, so that they stay open at the next pause. */
const [opened, setOpened] = createSignal<ReadonlySet<string>>(new Set(["0"]));
const toggle = (path: string) => {
  const next = new Set(opened());
  if (!next.delete(path)) next.add(path);
  // Only so many, because names never repeat in some programs.
  setOpened(new Set([...next].slice(-500)));
};

/** Reads a list of values again at each pause, and keeps the old one until the new one is there. */
function reading(what: () => { ask: "scopes"; frame: string } | { ask: "inside"; value: string } | null) {
  const [list, setList] = createSignal<DebugValue[]>();
  const [problem, setProblem] = createSignal<string>();
  let last = 0;
  createEffect(
    on([what, round], ([request]) => {
      const now = ++last;
      if (!request || !isPaused()) return;
      ask<DebugValue[]>(request).then(
        (found) => now === last && (setProblem(undefined), setList(found)),
        (error) => now === last && setProblem(String(error)),
      );
    }),
  );
  onCleanup(() => last++);
  return { list, problem };
}

function Parts(props: { value: string; path: string; depth: number }) {
  const { list, problem } = reading(() => ({ ask: "inside", value: props.value }));
  return (
    <>
      <Show when={problem()}>
        <p class="value-row faint">{problem()}</p>
      </Show>
      <Index each={list()}>
        {(value) => <Value value={value()} path={`${props.path}/${value().name}`} depth={props.depth} parent={props.value} />}
      </Index>
      <Show when={list()?.length === 0}>
        <p class="value-row faint" style={{ "--depth": props.depth }}>{t("nothingInside")}</p>
      </Show>
    </>
  );
}

function Value(props: { value: DebugValue; path: string; depth: number; parent?: string; extra?: JSX.Element }) {
  const [editing, setEditing] = createSignal(false);
  const isOpen = () => !!props.value.inside && opened().has(props.path);
  const menu = (): MenuItem[] => [
    ...(props.parent ? [{ label: t("changeValue"), run: () => setEditing(true) }] : []),
    { label: t("copyValue"), run: () => void copyText(props.value.value) },
    { label: t("addWatch"), run: () => watch(props.value.name) },
  ];
  const save = (input: HTMLInputElement) => {
    setEditing(false);
    if (props.parent && input.value !== props.value.value) void setValue(props.parent, props.value.name, input.value);
  };
  const kind = () => {
    const text = props.value.value;
    if (/^-?[\d.]+(e[+-]?\d+)?$/i.test(text)) return "number";
    if (/^(['"]|b['"]|r['"])/.test(text)) return "string";
    return /^(true|false|null|undefined|none)$/i.test(text) ? "word" : "";
  };
  return (
    <>
      <div
        class="value-row"
        style={{ "--depth": props.depth }}
        title={props.value.kind ? `${props.value.name}: ${props.value.kind}` : props.value.name}
        onContextMenu={(event) => (event.stopPropagation(), openMenu(event, menu()))}
        onDblClick={() => props.parent && !props.value.inside && setEditing(true)}
      >
        <Show when={props.value.inside} fallback={<span class="no-twist" />}>
          <button type="button" class="twist" aria-expanded={isOpen()} aria-label={props.value.name} onClick={() => toggle(props.path)}>
            <Icon name="chevron" />
          </button>
        </Show>
        <span class="value-name" onClick={() => props.value.inside && toggle(props.path)}>
          {plain(props.value.name)}
        </span>
        <Show
          when={editing()}
          fallback={<span class={`value-text ${kind()}`}>{plain(props.value.value.slice(0, 500))}</span>}
        >
          <input
            type="text"
            dir="ltr"
            value={props.value.value}
            aria-label={t("changeValue")}
            ref={(input) => requestAnimationFrame(() => input.select())}
            onBlur={() => setEditing(false)}
            onKeyDown={(event) => {
              if (event.key === "Enter") save(event.currentTarget);
              if (event.key === "Escape") setEditing(false);
              event.stopPropagation();
            }}
          />
        </Show>
        {props.extra}
      </div>
      <Show when={isOpen() && props.value.inside}>
        {(inside) => <Parts value={inside()} path={props.path} depth={props.depth + 1} />}
      </Show>
    </>
  );
}

/** A value by itself, as over a word in the editor. */
export const ValueTree = (props: { value: DebugValue }) => (
  <div class="values" dir="ltr">
    <Value value={props.value} path={`hover/${props.value.name}`} depth={0} />
  </div>
);

function Variables() {
  const { list, problem } = reading(() => {
    const id = frame()?.id;
    return id ? { ask: "scopes", frame: id } : null;
  });
  return (
    <div class="values" classList={{ old: !isPaused() }} dir="ltr">
      <Show when={problem()}>
        <p class="value-row faint">{problem()}</p>
      </Show>
      <Index each={list()}>
        {(scope, at) => {
          // The first group has the local names, so it starts open.
          const path = String(at);
          return (
            <>
              <button type="button" class="value-row scope" aria-expanded={opened().has(path)} onClick={() => toggle(path)}>
                <Icon name="chevron" />
                {scope().name}
              </button>
              <Show when={opened().has(path) && scope().inside}>
                {(inside) => <Parts value={inside()} path={path} depth={1} />}
              </Show>
            </>
          );
        }}
      </Index>
    </div>
  );
}

function Watched(props: { text: string }) {
  const [value, setValue] = createSignal<DebugValue>();
  let last = 0;
  createEffect(
    on([round, () => frame()?.id], ([, id]) => {
      const now = ++last;
      if (!id) return;
      const nothing = { name: props.text, value: t("notHere"), kind: "", inside: null, slow: false };
      ask<DebugValue>({ ask: "evaluate", frame: id, text: props.text, show: false }).then(
        (found) => now === last && setValue(found),
        () => now === last && setValue(nothing),
      );
    }),
  );
  onCleanup(() => last++);
  const shown = () => value() ?? { name: props.text, value: "", kind: "", inside: null, slow: false };
  return (
    <Value
      value={shown()}
      path={`watch/${props.text}`}
      depth={0}
      extra={<IconButton icon="close" label={t("remove")} onClick={() => unwatch(props.text)} />}
    />
  );
}

function Watches() {
  return (
    <div class="values" classList={{ old: !isPaused() }} dir="ltr">
      <For each={watches()}>{(text) => <Watched text={text} />}</For>
      <input
        type="text"
        class="add-watch"
        dir="ltr"
        placeholder={t("addWatch")}
        aria-label={t("addWatch")}
        onKeyDown={(event) => {
          if (event.key !== "Enter") return;
          watch(event.currentTarget.value.trim());
          event.currentTarget.value = "";
        }}
      />
    </div>
  );
}

// ----- where it is -----

function CallStack(props: { now: DebugSession }) {
  const frames = () => (
    <For each={isPaused() ? props.now.frames : []}>
      {(one) => (
        <button
          type="button"
          class="tree-row frame"
          classList={{ selected: one.id === frame()?.id, quiet: one.quiet }}
          title={one.path ? `${one.name}\n${one.path}:${one.line}` : one.name}
          onClick={() => showFrame(one)}
        >
          <span class="target" dir="ltr">{plain(one.name)}</span>
          <Show when={one.path}>
            {(path) => <span class="faint" dir="ltr">{`${plain(nameOf(path()))}:${one.line}`}</span>}
          </Show>
        </button>
      )}
    </For>
  );
  return (
    <Show when={props.now.threads.length > 1} fallback={frames()}>
      <For each={props.now.threads}>
        {(thread) => (
          <>
            <button type="button" class="tree-row thread" disabled={!thread.paused} onClick={() => act({ act: "thread", thread: thread.id })}>
              <span class="target" dir="ltr">{plain(thread.name)}</span>
              <span class="faint">{t(thread.paused ? "paused" : "debug_running")}</span>
            </button>
            <Show when={thread.id === props.now.thread}>{frames()}</Show>
          </>
        )}
      </For>
    </Show>
  );
}

function Breakpoints(props: { project: string }) {
  const own = createMemo(() =>
    state.breakpoints.filter((point) => point.project === props.project).sort((a, b) => a.path.localeCompare(b.path) || a.line - b.line),
  );
  const choices: PauseOn[] = ["nothing", "uncaught", "all"];
  return (
    <>
      <Menu
        label={t("pauseOn")}
        class="tree-row pause-on"
        items={() =>
          choices.map((pauseOn) => ({
            label: t(`pauseOn_${pauseOn}`),
            checked: state.pauseOn === pauseOn,
            run: () => void attempt({ call: "setPauseOn", pauseOn }),
          }))
        }
      >
        <span class="target">{t(`pauseOn_${state.pauseOn}`)}</span>
        <Icon name="chevron" />
      </Menu>
      <For each={own()}>
        {(point) => (
          <div class="tree-row with-actions point" classList={{ refused: point.refused }}>
            <input
              type="checkbox"
              checked={point.enabled}
              aria-label={t(point.enabled ? "pointOff" : "pointOn")}
              onChange={(event) => editBreakpoint(point, point.line, { enabled: event.currentTarget.checked })}
            />
            <button
              type="button"
              class="row-main"
              title={point.refused ? t("pointRefused") : `${point.path}:${point.line}`}
              onClick={() => openFile(point, { line: point.line, focus: true })}
            >
              <span class="tree-name" dir="ltr">{`${nameOf(point.path)}:${point.line}`}</span>
              <span class="target faint" dir="ltr">{plain(point.log ?? point.condition ?? folderOf(point.path))}</span>
            </button>
            <IconButton icon="close" label={t("removePoint")} onClick={() => removeBreakpoint(point, point.line)} />
          </div>
        )}
      </For>
      <Show when={!own().length}>
        <p class="empty small">{t("noPoints")}</p>
      </Show>
    </>
  );
}

// ----- the sidebar -----

const [closed, setClosed] = remembered<string>("debugClosed", "");
function Section(props: { name: string; title: string; children: JSX.Element }) {
  const isOpen = () => !closed().split(" ").includes(props.name);
  const flip = () => {
    const others = closed().split(" ").filter((one) => one && one !== props.name);
    setClosed((isOpen() ? [...others, props.name] : others).join(" "));
  };
  return (
    <section class="debug-section">
      <button type="button" class="tree-row section-head" aria-expanded={isOpen()} onClick={flip}>
        <Icon name="chevron" />
        <span class="target">{props.title}</span>
      </button>
      <Show when={isOpen()}>{props.children}</Show>
    </section>
  );
}

const KINDS = { python: "Python", node: "Node.js", native: "Rust / C++" };

function Starter(props: { project: string }) {
  const known = () => configsOf(props.project);
  const config = () => configOf(props.project);
  // Scripts and programs can change while this is open.
  let soon: ReturnType<typeof setTimeout> | undefined;
  const load = () => {
    clearTimeout(soon);
    soon = setTimeout(() => void loadConfigs(props.project), 200);
  };
  onCleanup(() => clearTimeout(soon));
  createEffect(on([() => props.project, () => activeFile(props.project)], load));
  const stopFollowing = onFiles(({ project, paths }) => {
    const names = /(^|\/)(launch\.json|package\.json|Cargo\.toml)$/i;
    if (project === props.project && paths.some((path) => names.test(path))) load();
  });
  onCleanup(stopFollowing);
  return (
    <Show when={known()?.list} fallback={<p class="empty">{t("loading")}</p>}>
      <Show when={config()} fallback={<p class="empty">{t("nothingToDebug")}</p>}>
        {(config) => (
          <>
            <div class="starter">
              <button type="button" class="primary" data-first title={keysOf("startDebugging")} disabled={!!config().missing} onClick={() => void start(props.project)}>
                <Icon name="play" />
                {t("start")}
              </button>
              <Menu
                label={t("whatToStart")}
                class="starter-pick"
                items={() =>
                  (known()?.list ?? []).map((one) => ({
                    label: plain(one.name),
                    note: KINDS[one.kind],
                    checked: one.id === config().id,
                    run: () => pickConfig(props.project, one.id),
                  }))
                }
              >
                <span class="target" dir="ltr">{plain(config().name)}</span>
                <Icon name="chevron" />
              </Menu>
            </div>
            <Show when={config().missing}>
              {(missing) => (
                <div class="debug-missing">
                  <p>{t("debuggerMissing", { name: KINDS[config().kind], what: missing() })}</p>
                  <button
                    type="button"
                    class="primary"
                    disabled={!!known()?.installing}
                    onClick={() => void install(props.project, config().kind)}
                  >
                    {t(known()?.installing ? "installing" : "install")}
                  </button>
                </div>
              )}
            </Show>
          </>
        )}
      </Show>
    </Show>
  );
}

export function DebugView() {
  const id = () => treeProject()?.id ?? "";
  const programs = () => state.debug.filter((one) => one.project === id());
  return (
    <>
      <div class="side-title">
        {t("debug")}
        <span class="space" />
        <span class="faint" dir="auto">{treeProject()?.name}</span>
      </div>
      <Switch fallback={<p class="empty">{t("startHere")}</p>}>
        <Match when={treeProject() && !treeProject()?.trusted}>
          <button type="button" class="untrusted" onClick={() => setDialog({ kind: "trust", project: id() })}>
            {t("untrusted")}
          </button>
        </Match>
        <Match when={treeProject()}>
          <Starter project={id()} />
          <div class="side-list">
            <Show when={programs().length > 1}>
              <Section name="programs" title={t("programs")}>
                <For each={programs()}>
                  {(one) => (
                    <button type="button" class="tree-row frame" classList={{ selected: one.id === program()?.id }} onClick={() => choose(one.id)}>
                      <span class="target" dir="ltr">{plain(one.name)}</span>
                      <span class="faint">{phaseText(one)}</span>
                    </button>
                  )}
                </For>
              </Section>
            </Show>
            <Show when={program() && isLive(program()!) && program()}>
              {(now) => (
                <>
                  <Section name="variables" title={t("variables")}>
                    <Variables />
                  </Section>
                  <Section name="watch" title={t("watch")}>
                    <Watches />
                  </Section>
                  <Section name="stack" title={t("callStack")}>
                    <CallStack now={now()} />
                  </Section>
                </>
              )}
            </Show>
            <Section name="points" title={t("breakpoints")}>
              <Breakpoints project={id()} />
            </Section>
          </div>
        </Match>
      </Switch>
    </>
  );
}

// ----- the bar above the panes -----

const [consoleOpen, setConsoleOpen] = remembered<"on" | "off">("console", "on");

export function DebugBar() {
  return (
    <Show when={program()}>
      {(now) => {
        const paused = () => now().phase === "paused";
        const live = () => isLive(now());
        return (
          <div class="debug-bar" classList={{ paused: paused() }} role="toolbar" aria-label={t("debug")}>
            <Show
              when={live()}
              fallback={<IconButton icon="refresh" label={t("runAgain")} onClick={() => act({ act: "restart" })} />}
            >
              <Show
                when={paused()}
                fallback={<IconButton icon="pause" label={`${t("pause")}${hint("pause")}`} onClick={() => act({ act: "pause" })} />}
              >
                <IconButton icon="play" class="go" label={`${t("continue")}${hint("startDebugging")}`} onClick={continueOrStart} />
              </Show>
              <span class="steps" classList={{ idle: !paused() }}>
                <IconButton icon="stepOver" label={`${t("stepOver")}${hint("stepOver")}`} onClick={() => paused() && act({ act: "stepOver" })} />
                <IconButton icon="stepIn" label={`${t("stepIn")}${hint("stepIn")}`} onClick={() => paused() && act({ act: "stepIn" })} />
                <IconButton icon="stepOut" label={`${t("stepOut")}${hint("stepOut")}`} onClick={() => paused() && act({ act: "stepOut" })} />
              </span>
              <IconButton icon="refresh" label={`${t("restartProgram")}${hint("restartDebugging")}`} onClick={() => act({ act: "restart" })} />
              <IconButton icon="stop" class="end" label={`${t("stop")}${hint("stopDebugging")}`} onClick={() => act({ act: "stop" })} />
            </Show>
            <span class="debug-name" dir="ltr">{plain(now().name)}</span>
            <span class="faint">{phaseText(now())}</span>
            <span class="target debug-note" dir="ltr" title={noteOf(now())}>{plain(noteOf(now())?.split("\n")[0] ?? "")}</span>
            <Show when={now().memoryMb}>
              <span class="faint">{memory(now().memoryMb)}</span>
            </Show>
            <Show when={now().note}>
              <button type="button" class="ask-claude" onClick={askClaude}>
                <Icon name="spark" />
                {t("fixWithClaude")}
              </button>
            </Show>
            <IconButton
              icon="list"
              label={t("output")}
              pressed={consoleOpen() === "on"}
              onClick={() => setConsoleOpen(consoleOpen() === "on" ? "off" : "on")}
            />
            <Show when={!live()}>
              <IconButton icon="close" label={t("close")} onClick={() => act({ act: "close" })} />
            </Show>
          </div>
        );
      }}
    </Show>
  );
}

// ----- output -----

const [height, setHeight] = remembered<string>("consoleHeight", "200");
const LINE = 18;

export function Console() {
  return (
    <Show when={consoleOpen() === "on" && program()?.id}>
      {(id) => {
        let box!: HTMLDivElement;
        const lines = createMemo(() => linesOf(id()));
        const [top, setTop] = createSignal(0);
        const [size, setSize] = createSignal(200);
        let atEnd = true;
        const first = () => Math.max(0, Math.floor(top() / LINE) - 5);
        const shown = createMemo(() => lines().slice(first(), first() + Math.ceil(size() / LINE) + 10));
        onMount(() => {
          const observer = new ResizeObserver(() => {
            setSize(box.clientHeight);
            if (atEnd) box.scrollTop = box.scrollHeight;
          });
          observer.observe(box);
          onCleanup(() => observer.disconnect());
        });
        // Follows the newest line, unless the user scrolled up to read.
        createEffect(on(lines, () => atEnd && (box.scrollTop = box.scrollHeight)));
        const past: string[] = [];
        let at = 0;
        const key = (event: KeyboardEvent & { currentTarget: HTMLInputElement }) => {
          const input = event.currentTarget;
          const step = { ArrowUp: -1, ArrowDown: 1 }[event.key];
          if (step) {
            event.preventDefault();
            at = Math.max(0, Math.min(past.length, at + step));
            input.value = past[at] ?? "";
          }
          if (event.key !== "Enter" || !input.value.trim()) return;
          atEnd = true;
          void evaluate(input.value);
          past.push(input.value);
          past.splice(0, past.length - 100);
          at = past.length;
          input.value = "";
        };
        const drag = (event: PointerEvent & { currentTarget: HTMLElement }) => {
          const from = { y: event.clientY, height: Number(height()) };
          const bar = event.currentTarget;
          bar.setPointerCapture(event.pointerId);
          const move = (event: PointerEvent) =>
            setHeight(String(Math.round(Math.max(80, Math.min(innerHeight * 0.7, from.height + from.y - event.clientY)))));
          bar.addEventListener("pointermove", move);
          bar.addEventListener("lostpointercapture", () => bar.removeEventListener("pointermove", move), { once: true });
        };
        return (
          <div class="console" style={{ height: `${height()}px` }}>
            <div class="console-edge" onPointerDown={drag} />
            <div class="console-head">
              <span>{t("output")}</span>
              <span class="space" />
              <IconButton
                icon="copy"
                label={t("copyOutput")}
                onClick={() => void copyText(lines().map((line) => line.text).join("\n"))}
              />
              <IconButton icon="spark" label={t("fixWithClaude")} onClick={askClaude} />
              <IconButton icon="trash" label={t("clearOutput")} onClick={() => clearConsole(id())} />
              <IconButton icon="close" label={t("hideOutput")} onClick={() => setConsoleOpen("off")} />
            </div>
            <div
              ref={box}
              class="console-lines"
              dir="ltr"
              role="log"
              onScroll={() => {
                setTop(box.scrollTop);
                atEnd = box.scrollTop + box.clientHeight >= box.scrollHeight - LINE;
              }}
            >
              <div style={{ height: `${lines().length * LINE}px` }}>
                <div style={{ transform: `translateY(${first() * LINE}px)` }}>
                  <Index each={shown()}>{(line) => <div class={`console-line of-${line().kind}`}>{plain(line().text) || " "}</div>}</Index>
                </div>
              </div>
            </div>
            <Show when={program() && isLive(program()!)}>
              <div class="console-ask" dir="ltr">
                <Icon name="chevron" />
                <input type="text" placeholder={t("evaluateHint")} aria-label={t("evaluate")} onKeyDown={key} />
              </div>
            </Show>
          </div>
        );
      }}
    </Show>
  );
}
