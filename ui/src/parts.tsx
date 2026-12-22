// Small building blocks used everywhere.
import {
  For,
  type JSX,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  on,
  onCleanup,
  onMount,
} from "solid-js";

import type { Session } from "./generated/Session";
import { unread } from "./store";
import { type Key, rightToLeft, t } from "./text";

/** Our names for the icons of VS Code's own set (Codicons, CC BY 4.0). */
const ICONS = {
  files: "files",
  newSession: "comment-discussion",
  folderOpen: "folder-opened",
  sidebar: "layout-sidebar-left",
  archive: "archive",
  bell: "bell",
  next: "arrow-circle-right",
  list: "menu",
  stop: "primitive-square",
  plus: "add",
  close: "close",
  more: "ellipsis",
  right: "split-horizontal",
  down: "split-vertical",
  maximise: "screen-full",
  restore: "screen-normal",
  chevron: "chevron-right",
  send: "arrow-up",
  clip: "attach",
  end: "arrow-down",
  pin: "pin",
  history: "history",
  slash: "symbol-operator",
  edit: "edit",
  microphone: "mic",
  waves: "pulse",
  file: "file",
  fast: "zap",
  mobile: "device-mobile",
  chat: "comment",
  code: "code",
  terminal: "terminal",
  search: "search",
  globe: "globe",
  save: "save",
  eye: "eye",
  up: "chevron-up",
  refresh: "refresh",
  collapse: "collapse-all",
  folder: "folder",
  git: "source-control",
  minus: "remove",
  undo: "discard",
  sync: "sync",
  error: "error",
  warning: "warning",
  spark: "sparkle",
  debug: "debug-alt",
  copy: "copy",
  trash: "trash",
  play: "play",
  pause: "debug-pause",
  stepOver: "debug-step-over",
  stepIn: "debug-step-into",
  stepOut: "debug-step-out",
  clock: "clock",
  check: "check",
  down1: "chevron-down",
} as const;
export type IconName = keyof typeof ICONS;

export function Icon(props: { name: IconName }) {
  return <i class={`icon codicon codicon-${ICONS[props.name]}`} data-icon={props.name} aria-hidden="true" />;
}

export function IconButton(props: {
  icon: IconName;
  label: string;
  onClick: (event: MouseEvent) => void;
  pressed?: boolean;
  disabled?: boolean;
  class?: string;
}) {
  return (
    <button
      type="button"
      disabled={props.disabled}
      class={`icon-button ${props.class ?? ""}`}
      title={props.label}
      aria-label={props.label}
      aria-pressed={props.pressed}
      onClick={(event) => props.onClick(event)}
    >
      <Icon name={props.icon} />
    </button>
  );
}

/** The state of a session. Each state has its own shape, not only its own colour. */
export function Mark(props: { session: Session | undefined }) {
  const kind = (): Key => {
    const session = props.session;
    if (!session) return "asleep";
    if (session.phase === "idle" || session.phase === "asleep") {
      return unread(session) ? "unread" : session.phase;
    }
    return session.phase;
  };
  return (
    <svg class={`mark ${kind()}`} viewBox="0 0 12 12" role="img" aria-label={t(kind())}>
      <title>{t(kind())}</title>
      <Show when={kind() === "needsYou"}>
        <path class="solid" d="M6 .8l5.4 10H.6z" />
        <path class="cut" d="M6 4.4v3M6 9h.01" />
      </Show>
      <Show when={kind() === "crashed"}>
        <path d="M2.5 2.5l7 7M9.5 2.5l-7 7" />
      </Show>
      <Show when={kind() === "unread"}>
        <path d="M2 6.4l2.8 2.8L10.2 3" />
      </Show>
      <Show when={["running", "starting", "background"].includes(kind())}>
        <circle class="track" cx="6" cy="6" r="4.2" />
        <path class="spin" d="M6 1.8a4.2 4.2 0 0 1 4.2 4.2" />
      </Show>
      <Show when={kind() === "idle"}>
        <circle class="solid" cx="6" cy="6" r="3" />
      </Show>
      <Show when={kind() === "asleep"}>
        <circle cx="6" cy="6" r="3" />
      </Show>
    </svg>
  );
}

export type MenuItem =
  | { heading: true; label: string }
  | {
      heading?: false;
      label: string;
      note?: string;
      checked?: boolean;
      danger?: boolean;
      disabled?: boolean;
      run: () => void;
    };

function MenuItems(props: { items: MenuItem[]; close: () => void }) {
  return (
    <For each={props.items} fallback={<p class="empty">{t("loading")}</p>}>
      {(item) =>
        item.heading ? (
          <div class="group">{item.label}</div>
        ) : (
          <button
            type="button"
            role={item.checked === undefined ? "menuitem" : "menuitemradio"}
            aria-checked={item.checked}
            classList={{ danger: item.danger }}
            disabled={item.disabled}
            onClick={(event) => {
              event.stopPropagation();
              props.close();
              item.run();
            }}
          >
            <span class="menu-label">{item.label}</span>
            <Show when={item.note}>
              <span class="menu-note">{item.note}</span>
            </Show>
          </button>
        )
      }
    </For>
  );
}

function moveInMenu(event: KeyboardEvent & { currentTarget: HTMLElement }) {
  const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
  if (!step) return;
  event.preventDefault();
  const items = [...event.currentTarget.querySelectorAll<HTMLElement>("button:not(:disabled)")];
  const at = items.indexOf(document.activeElement as HTMLElement);
  items.at((at + step) % items.length)?.focus();
}

const [pointMenu, setPointMenu] = createSignal<{ x: number; y: number; items: MenuItem[] } | null>(null);
/** Opens a menu where the user clicked with the right button. */
export function openMenu(event: MouseEvent, items: MenuItem[]) {
  event.preventDefault();
  setPointMenu({ x: event.clientX, y: event.clientY, items });
}

/** The menu that `openMenu` fills. The window has one. */
export function PointMenu() {
  return (
    <Show when={pointMenu()} keyed>
      {(menu) => {
        let list!: HTMLDivElement;
        const back = document.activeElement as HTMLElement | null;
        onMount(() => {
          list.showPopover();
          const { width, height } = list.getBoundingClientRect();
          const x = rightToLeft() ? menu.x - width : menu.x;
          list.style.left = `${Math.max(4, Math.min(x, innerWidth - width - 8))}px`;
          list.style.top = `${Math.max(4, Math.min(menu.y, innerHeight - height - 8))}px`;
          list.querySelector<HTMLElement>("button:not(:disabled)")?.focus();
        });
        return (
          <div
            ref={list}
            popover="auto"
            class="menu"
            role="menu"
            onKeyDown={moveInMenu}
            onToggle={(event) => {
              if ((event as ToggleEvent).newState !== "closed") return;
              if (document.activeElement === document.body) back?.focus();
              if (pointMenu() === menu) setPointMenu(null);
            }}
          >
            <MenuItems items={menu.items} close={() => list.hidePopover()} />
          </div>
        );
      }}
    </Show>
  );
}

/** A button that opens a list. The browser closes it on Esc or a click elsewhere. */
export function Menu(props: {
  label: string;
  class?: string;
  items: () => MenuItem[];
  onOpen?: () => void;
  button?: (element: HTMLButtonElement) => void;
  children: JSX.Element;
}) {
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);
  let button!: HTMLButtonElement;
  let list!: HTMLDivElement;
  const place = () => {
    const at = button.getBoundingClientRect();
    const box = list.getBoundingClientRect();
    const below = at.bottom + box.height + 8 < innerHeight;
    list.style.top = `${Math.max(4, below ? at.bottom + 2 : at.top - box.height - 2)}px`;
    list.style.left = `${Math.max(4, Math.min(at.left, innerWidth - box.width - 8))}px`;
    const items = list.querySelectorAll<HTMLElement>("button:not(:disabled)");
    ([...items].find((item) => item.ariaChecked === "true") ?? items[0])?.focus();
  };
  // The list can fill while it is open.
  createEffect(on(() => open() && props.items().length, (shown) => shown !== false && place()));
  return (
    <>
      <button
        ref={(element) => {
          button = element;
          props.button?.(element);
        }}
        type="button"
        class={props.class ?? "icon-button"}
        title={props.label}
        aria-label={props.label}
        aria-haspopup="menu"
        aria-expanded={open()}
        popovertarget={id}
        onClick={(event) => event.stopPropagation()}
        onPointerEnter={() => {
          // In a row of menus, pointing at the next one opens it, as in other programs.
          if (!open() && button.parentElement?.matches("nav") && button.parentElement.querySelector('[aria-expanded="true"]')) {
            list.showPopover();
          }
        }}
      >
        {props.children}
      </button>
      <div
        ref={list}
        id={id}
        popover="auto"
        class="menu"
        role="menu"
        onKeyDown={moveInMenu}
        onToggle={(event) => {
          const opened = (event as ToggleEvent).newState === "open";
          setOpen(opened);
          if (opened) props.onOpen?.();
        }}
      >
        <Show when={open()}>
          <MenuItems items={props.items()} close={() => list.hidePopover()} />
        </Show>
      </div>
    </>
  );
}

const ROW = 22;
/** A list of which only the visible rows exist, because it can have tens of thousands. */
export function Virtual<T>(props: {
  rows: T[];
  children: (row: T, index: () => number) => JSX.Element;
  /** Keeps this row visible. */
  reveal?: number;
}) {
  let box!: HTMLDivElement;
  const [top, setTop] = createSignal(0);
  const [height, setHeight] = createSignal(600);
  onMount(() => {
    const observer = new ResizeObserver(() => setHeight(box.clientHeight));
    observer.observe(box);
    onCleanup(() => observer.disconnect());
  });
  const first = createMemo(() => Math.max(0, Math.floor(top() / ROW) - 5));
  const shown = createMemo(() =>
    props.rows.slice(first(), first() + Math.ceil(height() / ROW) + 10),
  );
  createEffect(
    on(
      () => props.reveal,
      (row) => {
        if (row === undefined || row < 0) return;
        const at = row * ROW;
        if (at < box.scrollTop) box.scrollTop = at;
        else if (at + ROW > box.scrollTop + box.clientHeight) {
          box.scrollTop = at + ROW - box.clientHeight;
        }
      },
    ),
  );
  return (
    <div ref={box} class="virtual" onScroll={() => setTop(box.scrollTop)}>
      <div style={{ height: `${props.rows.length * ROW}px` }}>
        <div style={{ transform: `translateY(${first() * ROW}px)` }}>
          <For each={shown()}>{(row, index) => props.children(row, () => first() + index())}</For>
        </div>
      </div>
    </div>
  );
}

export function Modal(props: {
  label: string;
  class?: string;
  onClose: () => void;
  children: JSX.Element;
}) {
  let element!: HTMLDialogElement;
  onMount(() => element.showModal());
  return (
    <dialog
      ref={element}
      class={props.class}
      aria-label={props.label}
      onClose={() => props.onClose()}
      onPointerDown={(event) => event.target === element && element.close()}
    >
      <div class="dialog-body">{props.children}</div>
    </dialog>
  );
}

/** A list with a search field. Enter or a click chooses. */
export function Picker(props: {
  label: string;
  items: {
    label: string;
    note?: string;
    /** A heading above the first item of each group. */
    group?: string;
    /** Keeps the list open. */
    stay?: boolean;
    /** Something else that can be done with the item. */
    side?: { icon: IconName; label: string; run: () => void };
    run: () => void;
  }[];
  empty?: string;
  /** How many to show at most. */
  limit?: number;
  onDone: () => void;
}) {
  const [search, setSearch] = createSignal("");
  const [chosen, setChosen] = createSignal(0);
  let list!: HTMLDivElement;
  const found = createMemo(() => {
    const words = search().toLowerCase().split(/\s+/).filter(Boolean);
    const fits = (text: string) => words.every((word) => text.toLowerCase().includes(word));
    return props.items.filter((item) => fits(`${item.label} ${item.note ?? ""}`)).slice(0, props.limit ?? 100);
  });
  const run = (index: number) => {
    const item = found()[index];
    if (!item) return;
    if (!item.stay) props.onDone();
    item.run();
  };
  const key = (event: KeyboardEvent) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (step && found().length) {
      event.preventDefault();
      setChosen((chosen() + step + found().length) % found().length);
      list.querySelectorAll("[role=option]")[chosen()]?.scrollIntoView({ block: "nearest" });
    } else if (event.key === "Enter") {
      event.preventDefault();
      run(chosen());
    }
  };
  return (
    <Modal label={props.label} class="picker" onClose={props.onDone}>
      <input
        type="text"
        dir="auto"
        autofocus
        placeholder={props.label}
        aria-label={props.label}
        onInput={(event) => {
          setSearch(event.currentTarget.value);
          setChosen(0);
        }}
        onKeyDown={key}
      />
      <div ref={list} class="picker-list" role="listbox">
        <For each={found()} fallback={<p class="empty">{props.empty ?? t("noResults")}</p>}>
          {(item, index) => (
            <>
              <Show when={item.group && item.group !== found()[index() - 1]?.group}>
                <div class="group">{item.group}</div>
              </Show>
              <div class="picker-row">
                <button
                  type="button"
                  role="option"
                  tabindex="-1"
                  aria-selected={index() === chosen()}
                  onClick={() => run(index())}
                >
                  <span class="target" dir="auto">
                    {item.label}
                  </span>
                  <span class="faint" dir="auto">
                    {item.note}
                  </span>
                </button>
                <Show when={item.side}>
                  {(side) => (
                    <IconButton icon={side().icon} label={side().label} onClick={() => side().run()} />
                  )}
                </Show>
              </div>
            </>
          )}
        </For>
      </div>
    </Modal>
  );
}
