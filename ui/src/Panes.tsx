// The area with all panes. Panes are placed by position, not nested, so that rearranging them never
// rebuilds a conversation or loses what is being typed.
import {
  For,
  type JSX,
  Show,
  Suspense,
  createEffect,
  createMemo,
  createSignal,
  lazy,
  onCleanup,
  onMount,
} from "solid-js";

import { Conversation } from "./Chat";
import { ChatHead } from "./Conversations";
import { hint, keysOf } from "./keys";
import { MessageBox } from "./Composer";
import {
  change,
  chooseTab,
  closeSession,
  drop,
  dropTab,
  focusPane,
  hidePane,
  hideTool,
  newSession,
  pickFolder,
  showAlone,
  showSession,
  showTool,
  split,
  toggleZoom,
} from "./actions";
import type { Session } from "./generated/Session";
import * as tree from "./layout";
import { FilesView } from "./Explorer";
import { isFormatted, isMarkdown, minimap, setMinimap, setWrap, toggleFormatted, wrap } from "./files";
import { Icon, IconButton, type IconName, Mark, Menu, type MenuItem, openMenu } from "./parts";
import {
  attempt,
  focused,
  markRead,
  pane,
  panes,
  project,
  projectOf,
  projectThemes,
  root,
  saveLayout,
  session,
  sessionTitle,
  setDialog,
  setRoot,
  state,
  zoomed,
} from "./store";
import { type Key, memory, rightToLeft, t } from "./text";

const TerminalPart = lazy(() => import("./Terminal"));
const CodePart = lazy(() => import("./Editor"));
const FileTab = lazy(() => import("./Editor").then((all) => ({ default: all.FileTab })));

// ----- dragging panes and sessions -----

type What = {
  /** The pane that moves, or whose tab does. */
  pane?: string;
  tab?: string;
  contents: Partial<tree.Contents>;
};
type Drag = { what: What; label: string };
/** With `at`, the place in the row of tabs. */
type Target = { pane: string; edge: tree.Edge; at?: number };
const [drag, setDrag] = createSignal<(Drag & { x: number; y: number; target?: Target }) | null>(null);
export { drag, setDrag };

function targetAt(x: number, y: number, what: What): Target | undefined {
  const over = document.elementFromPoint(x, y);
  const element = over?.closest<HTMLElement>("[data-pane]");
  const id = element?.dataset.pane;
  if (!element || !id) return undefined;
  const isTab = what.tab !== undefined;
  if (isTab && id === what.pane && over?.closest("header")) {
    const tabs = [...element.querySelectorAll("[data-tab]")].map((tab) => tab.getBoundingClientRect());
    const before = tabs.filter((tab) => {
      const middle = tab.left + tab.width / 2;
      return rightToLeft() ? middle > x : middle < x;
    });
    return { pane: id, edge: "center", at: before.length };
  }
  const body = isTab ? element.querySelector(".pane-body") : null;
  const box = (body ?? element).getBoundingClientRect();
  const across = (x - box.left) / box.width;
  const sides: [number, tree.Edge][] = [
    [rightToLeft() ? 1 - across : across, "left"],
    [rightToLeft() ? across : 1 - across, "right"],
    [(y - box.top) / box.height, "top"],
    [(box.bottom - y) / box.height, "bottom"],
  ];
  const [distance, edge] = sides.reduce((near, side) => (side[0] < near[0] ? side : near));
  const at = distance < 0.25 ? edge : "center";
  // A tab stays with its project.
  const strange = isTab && projectOf(pane(id))?.id !== projectOf(pane(what.pane))?.id;
  return strange && at === "center" ? undefined : { pane: id, edge: at };
}

/** Starts a drag once the pointer has moved enough to not be a click. */
export function startDrag(event: PointerEvent, what: What, label: string) {
  if (event.button !== 0 || (event.target as HTMLElement).closest(".icon-button")) return;
  const from = { x: event.clientX, y: event.clientY };
  const end = new AbortController();
  const listen = { signal: end.signal };
  const move = (event: PointerEvent) => {
    const { clientX: x, clientY: y } = event;
    if (!drag() && Math.hypot(x - from.x, y - from.y) < 6) return;
    setDrag({ what, label, x, y, target: targetAt(x, y, what) });
  };
  const finish = (dropped: boolean) => {
    end.abort();
    const target = drag()?.target;
    if (drag()) {
      // A click that comes with the end of a drag is not meant as one. It follows at once or never.
      const ignore = (event: Event) => event.stopPropagation();
      addEventListener("click", ignore, true);
      setTimeout(() => {
        removeEventListener("click", ignore, true);
        setDrag(null);
      });
    }
    if (!dropped || !target) return;
    if (what.pane && what.tab !== undefined) {
      dropTab(what.pane, what.tab, target.pane, target.edge, target.at);
    } else drop(what, target.pane, target.edge);
  };
  addEventListener("pointermove", move, listen);
  addEventListener("pointerup", () => finish(true), listen);
  addEventListener("pointercancel", () => finish(false), listen);
  addEventListener("keydown", (event) => event.key === "Escape" && finish(false), listen);
}

// ----- one pane -----

/** Offers sessions to show, all or those of one project. */
function Chooser(props: { pane: string; project?: string }) {
  const hidden = () => {
    const shown = panes().map((pane) => pane.session);
    return state.sessions.filter(
      ({ id, project }) => !shown.includes(id) && (!props.project || project === props.project),
    );
  };
  const projects = () => state.projects.filter(({ id }) => !props.project || id === props.project);
  return (
    <div class="chooser">
      <Show when={props.project}>
        <p class="faint">{t("noSessionYet")}</p>
      </Show>
      <Show when={hidden().length}>
        <h2>{t("otherSessions")}</h2>
        <For each={hidden()}>
          {(session) => (
            <button
              type="button"
              class="choice"
              data-first
              onClick={() => {
                focusPane(props.pane, false);
                showSession(session.id);
              }}
            >
              <Mark session={session} />
              <span dir="auto">{sessionTitle(session)}</span>
              <span class="faint">{project(session.project)?.name}</span>
            </button>
          )}
        </For>
      </Show>
      <Show when={state.projects.length}>
        <h2>{t("startNew")}</h2>
        <For each={projects()}>
          {(project) => (
            <button
              type="button"
              class="choice"
              data-first
              onClick={() => void newSession(project.id, null, props.pane)}
            >
              <Icon name="folder" />
              <span dir="auto">{project.name}</span>
            </button>
          )}
        </For>
      </Show>
      <Show
        when={props.project}
        fallback={
          <button type="button" class="choice" data-first onClick={() => void pickFolder()}>
            <Icon name="plus" />
            {t("addProject")}
          </button>
        }
      >
        {(project) => (
          <button
            type="button"
            class="choice"
            onClick={() => setDialog({ kind: "saved", project: project() })}
          >
            <Icon name="history" />
            {t("savedConversations")}
          </button>
        )}
      </Show>
    </div>
  );
}

const TOOLS: Record<tree.Tool, { icon: IconName; label: Key }> = {
  tree: { icon: "files", label: "toolTree" },
  chat: { icon: "chat", label: "toolChat" },
  code: { icon: "code", label: "toolCode" },
  terminal: { icon: "terminal", label: "toolTerminal" },
};

/** The tab of a part that is always there. It can be hidden, which leaves a small button. */
function FixedTab(props: { leaf: tree.Leaf; tool: tree.Tool }) {
  const about = () => TOOLS[props.tool];
  const own = () => (props.tool === "chat" ? session(props.leaf.session) : undefined);
  const title = () => {
    const now = own();
    return now && sessionTitle(now);
  };
  const shown = () => props.leaf.tools.includes(props.tool);
  const choose = () => chooseTab(props.leaf.id, { tool: props.tool });
  const hide = () => hideTool(props.leaf.id, props.tool);
  const alone = () => showAlone(props.leaf.id, { tool: props.tool });
  const menu = () => [
    { label: t("showAlone"), run: alone },
    { label: t("showBeside"), run: () => showTool(props.leaf.id, props.tool) },
    { label: t("hideTab"), run: hide },
  ];
  return (
    <Show
      when={!props.leaf.hidden.includes(props.tool)}
      fallback={
        <IconButton
          icon={about().icon}
          class="hidden-tab"
          label={t("showTool", { n: t(about().label) })}
          onClick={choose}
        />
      }
    >
      <div
        class="pane-tab"
        classList={{ chosen: shown() }}
        onContextMenu={(event) => openMenu(event, menu())}
      >
        <button
          type="button"
          role="tab"
          aria-selected={shown()}
          title={title() ? `${t(about().label)}: ${title()}` : t(about().label)}
          aria-label={t(about().label)}
          onClick={choose}
          onDblClick={(event) => {
            event.stopPropagation();
            alone();
          }}
          onAuxClick={(event) => event.button === 1 && hide()}
        >
          <Show when={own()} fallback={<Icon name={about().icon} />}>
            <Mark session={own()} />
          </Show>
        </button>
        <IconButton icon="close" label={t("hideTab")} onClick={hide} />
      </div>
    </Show>
  );
}

/** The row of tabs of a pane: the fixed parts of its project and the open files. */
function Tabs(props: { leaf: tree.Leaf }) {
  const keys = createMemo(() => tree.tabsOf(props.leaf).map(tree.keyOfTab));
  const at = () => {
    const now = drag();
    return now?.what.tab !== undefined && now.target?.pane === props.leaf.id ? now.target.at : undefined;
  };
  return (
    <div
      class="pane-tabs"
      role="tablist"
      onWheel={(event) => {
        if (!event.deltaX) event.currentTarget.scrollLeft += event.deltaY;
      }}
    >
      <For each={keys()}>
        {(key, index) => {
          const file = key.startsWith("/") ? key.slice(1) : undefined;
          const label = () =>
            file === undefined ? t(TOOLS[key as tree.Tool].label) : (file.split("/").at(-1) ?? "");
          return (
            <div
              class="tab-place"
              classList={{
                before: at() === index(),
                after: at() === keys().length && index() === keys().length - 1,
              }}
              data-tab={key}
              onPointerDown={(event) => {
                event.stopPropagation();
                focusPane(props.leaf.id, false);
                startDrag(event, { pane: props.leaf.id, tab: key, contents: {} }, label());
              }}
            >
              <Show when={file} fallback={<FixedTab leaf={props.leaf} tool={key as tree.Tool} />}>
                {(path) => (
                  <Suspense>
                    <FileTab
                      leaf={props.leaf}
                      path={path()}
                      chosen={props.leaf.file === path() && props.leaf.tools.includes("code")}
                    />
                  </Suspense>
                )}
              </Show>
            </div>
          );
        }}
      </For>
    </div>
  );
}

function ChatPart(props: { leaf: tree.Leaf }) {
  return (
    <div class="part chat-part">
      <Show when={props.leaf.session} keyed fallback={<Chooser pane={props.leaf.id} project={projectOf(props.leaf)?.id} />}>
        {(_id) => (
          <Show when={session(props.leaf.session)}>
            {(session) => (
              <>
                <ChatHead session={session()} pane={props.leaf.id} />
                <Conversation session={session()} />
                <MessageBox session={session()} />
              </>
            )}
          </Show>
        )}
      </Show>
    </div>
  );
}

/** The least width at which a part can stand beside others. */
const least = (tool: tree.Tool) => (tool === "tree" ? 170 : 300);

/** Everything below the header of a pane. The parts are placed in a grid and never nested, so that
 * moving them does not build them again. */
function Body(props: { leaf: tree.Leaf }) {
  let box!: HTMLDivElement;
  const [width, setWidth] = createSignal(10_000);
  onMount(() => {
    const observer = new ResizeObserver(() => setWidth(box.clientWidth));
    observer.observe(box);
    onCleanup(() => observer.disconnect());
  });
  // Files and terminals need a project. Until there is one, the pane offers a choice.
  const places = createMemo((): ReturnType<typeof tree.placed> =>
    projectOf(props.leaf) ? tree.placed(props.leaf) : { beside: ["chat"], under: null },
  );
  const has = (tool: tree.Tool) => places().under === tool || places().beside.includes(tool);
  const wide = createMemo(() => places().beside.reduce((sum, tool) => sum + least(tool), 0) <= width());
  const isTree = (tool: tree.Tool) => tool === "tree" && places().beside.length > 1;
  /** Every part, with a line before each but the first. */
  const line = (sizes: string[]) => sizes.map((size) => `minmax(0, ${size})`).join(" 1px ");
  const columns = () =>
    places().beside.map((tool) =>
      isTree(tool) ? `${props.leaf.widths.tree}px` : `${props.leaf.widths[tool]}fr`,
    );
  const rows = () => {
    const all = places().beside.map((tool) => (isTree(tool) ? 0.7 : props.leaf.widths[tool]));
    const sum = all.reduce((sum, size) => sum + size, 0);
    return wide() ? [1] : all.map((size) => size / sum);
  };
  const style = (): JSX.CSSProperties => {
    const { above } = props.leaf;
    const under = places().under;
    const parts = line(rows().map((share) => `${under ? share * above : share}fr`));
    return {
      "grid-template-columns": wide() ? line(columns()) : "minmax(0, 1fr)",
      "grid-template-rows": under ? `${parts} 1px minmax(0, ${1 - above}fr)` : parts,
    };
  };
  const cell = (at: number): JSX.CSSProperties =>
    wide() ? { "grid-row": "1", "grid-column": `${at}` } : { "grid-row": `${at}`, "grid-column": "1" };
  const area = (tool: tree.Tool): JSX.CSSProperties =>
    places().under === tool
      ? { "grid-row": "-2 / -1", "grid-column": "1 / -1" }
      : cell(2 * places().beside.indexOf(tool) + 1);

  /** Follows the pointer until the button is released. */
  const follow = (event: PointerEvent, move: (event: PointerEvent) => void) => {
    event.preventDefault();
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    const end = new AbortController();
    addEventListener("pointermove", move, { signal: end.signal });
    addEventListener("pointerup", () => end.abort(), { signal: end.signal });
    addEventListener("pointercancel", () => end.abort(), { signal: end.signal });
  };
  const pullBetween = (event: PointerEvent, index: number) => {
    const [first, second] = [places().beside[index - 1], places().beside[index]];
    const boxes = [first, second].map((part) => box.querySelector(`[data-part="${part}"]`));
    const [one, two] = boxes.map((part) => part?.getBoundingClientRect());
    if (!first || !second || !one || !two) return;
    const { widths } = props.leaf;
    const side = wide();
    const whole = side ? one.width + two.width : one.height + two.height;
    follow(event, (event) => {
      const across = rightToLeft() ? one.right - event.clientX : event.clientX - one.left;
      const at = Math.min(whole * 0.9, Math.max(whole * 0.1, side ? across : event.clientY - one.top));
      const size = { [first]: at, [second]: whole - at };
      if (side && (isTree(first) || isTree(second))) {
        const tree = Math.max(120, size.tree ?? 0);
        return change(props.leaf.id, { widths: { ...widths, tree } });
      }
      // In rows, the files keep their share.
      if (isTree(first) || isTree(second)) return;
      const both = widths[first] + widths[second];
      const share = (both * at) / whole;
      change(props.leaf.id, { widths: { ...widths, [first]: share, [second]: both - share } });
    });
  };
  const pullUnder = (event: PointerEvent) => {
    const whole = box.getBoundingClientRect();
    follow(event, (event) => {
      const above = (event.clientY - whole.top) / whole.height;
      change(props.leaf.id, { above: Math.min(0.9, Math.max(0.1, above)) });
    });
  };

  const loading = () => <p class="empty">{t("loading")}</p>;
  return (
    <div ref={box} class="pane-body" style={style()}>
      <Show when={has("tree")}>
        <div class="part tree-part" data-part="tree" style={area("tree")}>
          <FilesView leaf={props.leaf} />
        </div>
      </Show>
      <Show when={has("chat")}>
        <div class="side" data-part="chat" style={area("chat")}>
          <ChatPart leaf={props.leaf} />
        </div>
      </Show>
      <Show when={has("code")}>
        <div class="side" data-part="code" style={area("code")}>
          <Suspense fallback={loading()}>
            <CodePart leaf={props.leaf} />
          </Suspense>
        </div>
      </Show>
      <Show when={has("terminal")}>
        <div class="side" data-part="terminal" style={area("terminal")}>
          <Suspense fallback={loading()}>
            <TerminalPart leaf={props.leaf} />
          </Suspense>
        </div>
      </Show>
      <For each={places().beside.slice(1).map((_, index) => index + 1)}>
        {(index) => (
          <div
            class={`between ${wide() ? "row" : "column"}`}
            role="separator"
            style={cell(2 * index)}
            onPointerDown={(event) => pullBetween(event, index)}
          />
        )}
      </For>
      <Show when={places().under}>
        <div
          class="between column"
          role="separator"
          style={{ "grid-row": "-3 / -2", "grid-column": "1 / -1" }}
          onPointerDown={pullUnder}
        />
      </Show>
      <Show when={!places().beside.length && !places().under}>
        <p class="empty">{t("allHidden")}</p>
      </Show>
    </div>
  );
}

function PaneActions(props: { leaf: tree.Leaf; session: Session | undefined }) {
  const markdown = () => {
    const { file, tools } = props.leaf;
    const project = projectOf(props.leaf)?.id;
    const shown = project && file && tools.includes("code") && isMarkdown(file);
    return shown ? { project, path: file } : undefined;
  };
  const items = (): MenuItem[] => {
    const now = props.session;
    const list: MenuItem[] = [];
    if (now) {
      list.push(
        {
          label: t(now.pinned ? "letSleep" : "keepAwake"),
          run: () => void attempt({ call: "pin", session: now.id, pinned: !now.pinned }),
        },
        { label: t("sleepNow"), run: () => void attempt({ call: "sleep", session: now.id }) },
        {
          label: t("savedConversations"),
          run: () => setDialog({ kind: "saved", project: now.project }),
        },
        { label: t("closeSession"), run: () => closeSession(now.id) },
      );
    }
    if (props.leaf.tools.includes("code")) {
      const [wraps, map] = [wrap() === "on", minimap() === "on"];
      list.push(
        { label: t("wrap"), note: keysOf("wrap"), checked: wraps, run: () => setWrap(wraps ? "off" : "on") },
        { label: t("minimap"), checked: map, run: () => setMinimap(map ? "off" : "on") },
      );
    }
    list.push({ label: t("splitDown"), run: () => split({}, "bottom", props.leaf.id) });
    return list;
  };
  return (
    <div class="pane-actions">
      <Show when={markdown()}>
        {(place) => (
          <IconButton
            icon="eye"
            label={t("showRendered")}
            pressed={isFormatted(place())}
            onClick={() => toggleFormatted(place())}
          />
        )}
      </Show>
      <IconButton
        icon="right"
        label={`${t("splitRight")}${hint("split")}`}
        onClick={() => split({}, "right", props.leaf.id)}
      />
      <Show when={panes().length > 1}>
        <IconButton
          icon={zoomed() ? "restore" : "maximise"}
          label={`${t(zoomed() ? "restore" : "maximise")}${hint("zoom")}`}
          onClick={() => toggleZoom(props.leaf.id)}
        />
      </Show>
      <Menu label={t("more")} items={items}>
        <Icon name="more" />
      </Menu>
      <IconButton icon="close" class="always" label={t("hidePane")} onClick={() => hidePane(props.leaf.id)} />
    </div>
  );
}

function Pane(props: { id: string; rect: tree.Rect | undefined }) {
  const leaf = createMemo(() => panes().find((pane) => pane.id === props.id));
  const shown = () => session(leaf()?.session);
  const active = () => focused() === props.id;
  const target = () => {
    const now = drag()?.target;
    return now?.pane === props.id && now.at === undefined ? now.edge : undefined;
  };
  const owner = () => projectOf(leaf());
  const label = () => {
    const current = shown();
    if (current) return sessionTitle(current);
    return owner()?.name ?? t("choose");
  };

  createEffect(() => {
    const current = shown();
    if (current && active() && document.hasFocus()) markRead(current);
  });

  return (
    <section
      class="pane"
      classList={{ active: active() && panes().length > 1, away: !!zoomed() && zoomed() !== props.id }}
      data-pane={props.id}
      data-theme={owner() && projectThemes()[owner()!.id] !== undefined && projectThemes()[owner()!.id] !== "system" ? projectThemes()[owner()!.id] : undefined}
      aria-label={label()}
      style={{
        "inset-inline-start": `${zoomed() === props.id ? 0 : props.rect?.x}%`,
        top: `${zoomed() === props.id ? 0 : props.rect?.y}%`,
        width: `${zoomed() === props.id ? 100 : props.rect?.w}%`,
        height: `${zoomed() === props.id ? 100 : props.rect?.h}%`,
      }}
      onFocusIn={() => focusPane(props.id, false)}
      onPointerDown={() => focusPane(props.id, false)}
    >
      {/* The name of the project has a row of its own, so the tabs below keep their room. */}
      <header
        class="pane-namebar"
        onPointerDown={(event) =>
          startDrag(event, { pane: props.id, contents: leaf() ?? {} }, owner()?.name ?? label())
        }
        onDblClick={() => panes().length > 1 && toggleZoom(props.id)}
      >
        <div class="pane-name" title={owner()?.folder}>
          <span class="tab-project" dir="auto">
            {owner()?.name ?? t("choose")}
          </span>
          <Show when={shown() && owner()?.profile === "full"}>
            <span class="full-mark">{t("full")}</span>
          </Show>
        </div>
        <span class="space" />
        <Show when={shown()?.memoryMb}>
          <span class="faint">{memory(shown()?.memoryMb ?? 0)}</span>
        </Show>
      </header>
      <header
        onPointerDown={(event) =>
          startDrag(event, { pane: props.id, contents: leaf() ?? {} }, owner()?.name ?? label())
        }
        onDblClick={() => panes().length > 1 && toggleZoom(props.id)}
      >
        <Show when={owner() && leaf()}>{(leaf) => <Tabs leaf={leaf()} />}</Show>
        <span class="space" />
        <Show when={leaf()}>{(leaf) => <PaneActions leaf={leaf()} session={shown()} />}</Show>
      </header>
      <Show when={leaf()}>{(leaf) => <Body leaf={leaf()} />}</Show>
      <Show when={target()}>
        {(edge) => <div class={`drop ${edge()} ${drag()?.what.tab === undefined ? "" : "low"}`} />}
      </Show>
    </section>
  );
}

// ----- all panes -----

export function Panes() {
  let area!: HTMLDivElement;
  const ids = createMemo(() => panes().map((pane) => pane.id), [], {
    equals: (a, b) => a.length === b.length && a.every((id, index) => id === b[index]),
  });
  const places = createMemo(() => tree.measure(root()));

  const pull = (event: PointerEvent, bar: tree.Bar) => {
    event.preventDefault();
    const handle = event.currentTarget as HTMLElement;
    handle.setPointerCapture(event.pointerId);
    const row = bar.dir === "row";
    const start = root();
    const from = row ? event.clientX : event.clientY;
    const size = ((row ? area.clientWidth : area.clientHeight) * bar.span) / 100;
    const flip = row && rightToLeft() ? -1 : 1;
    const move = (event: PointerEvent) => {
      const by = (flip * ((row ? event.clientX : event.clientY) - from)) / size;
      if (start) setRoot(tree.resize(start, bar.path, bar.index, by));
    };
    const end = () => {
      removeEventListener("pointermove", move);
      saveLayout();
    };
    addEventListener("pointermove", move);
    addEventListener("pointerup", end, { once: true });
  };

  return (
    <div ref={area} class="panes">
      <For each={ids()}>{(id) => <Pane id={id} rect={places().panes.get(id)} />}</For>
      <Show when={!zoomed()}>
        {/* Indexed by position, so that a bar survives while it is being pulled. */}
        <For each={places().bars.map((_, index) => index)}>
          {(index) => {
            const bar = () => places().bars[index];
            return (
              <div
                class={`bar ${bar()?.dir}`}
                role="separator"
                style={{
                  "inset-inline-start": `${bar()?.x}%`,
                  top: `${bar()?.y}%`,
                  width: bar()?.dir === "column" ? `${bar()?.w}%` : undefined,
                  height: bar()?.dir === "row" ? `${bar()?.h}%` : undefined,
                }}
                onPointerDown={(event) => {
                  const current = bar();
                  if (current) pull(event, current);
                }}
              />
            );
          }}
        </For>
      </Show>
      <Show when={!panes().length}>
        <div class="welcome">
          <Show when={state.projects.length} fallback={<p>{t("startHere")}</p>}>
            <Chooser pane="" />
          </Show>
          <Show when={!state.projects.length}>
            <button type="button" class="primary" onClick={() => void pickFolder()}>
              {t("addProject")}
            </button>
          </Show>
        </div>
      </Show>
    </div>
  );
}
