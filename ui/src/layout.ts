// The arrangement of panes, as a tree of splits. Pure functions; nothing here touches the page.

/** The parts of a pane: the project's files, the conversation, open files, and terminals. */
export type Tool = "tree" | "chat" | "code" | "terminal";
/** A tab: one of the fixed parts, or an open file. */
export type Tab = { tool: Tool; file?: string };
/** What a pane shows of one project: a row of tabs, and one or more of them below it. */
export type Contents = {
  session: string | null;
  /** Without a session, the project whose files and terminals are shown. */
  project: string | null;
  /** The parts that are visible now, in any order. */
  tools: Tool[];
  /** Fixed parts whose tab is only a small button. */
  hidden: Tool[];
  /** The order of the tabs, and of the parts beside each other. Every "code" is the place of one
   * open file; the last one is that of all further files. */
  order: Tool[];
  /** The part that goes below the others. */
  under: Tool | null;
  terminal: number | null;
  /** Open files, relative to the project's folder, and the one on top. */
  files: string[];
  file: string | null;
  /** The open file that was only looked at. The next one takes its place. */
  preview: string | null;
  /** The width of the files in pixels, that of other parts in comparison with each other, and the
   * share of what is above another part. */
  widths: Record<Tool, number>;
  above: number;
};
export type Leaf = Contents & { id: string };
export type Split = { dir: "row" | "column"; sizes: number[]; items: Node[] };
export type Node = Leaf | Split;
/** "left" means the side where reading starts, so layouts mirror in right-to-left languages. */
export type Edge = "left" | "right" | "top" | "bottom" | "center";
/** Percent of the whole area. */
export type Rect = { x: number; y: number; w: number; h: number };
export type Bar = Rect & { path: number[]; index: number; dir: Split["dir"]; span: number };

const MIN_SHARE = 0.08;
export const MAX_PANES = 16;

const isSplit = (node: Node): node is Split => "items" in node;

export const TOOLS: Tool[] = ["tree", "chat", "code", "terminal"];
export const MAX_FILES = 50;

export const empty = (session: string | null = null): Contents => ({
  session,
  project: null,
  tools: ["chat"],
  hidden: ["terminal"],
  order: TOOLS,
  under: "terminal",
  terminal: null,
  files: [],
  file: null,
  preview: null,
  widths: { tree: 230, chat: 1, code: 1, terminal: 1 },
  above: 0.65,
});

// ----- tabs -----

export const keyOfTab = (tab: Tab) => (tab.file === undefined ? tab.tool : `/${tab.file}`);

/** The tabs of a pane in their order, with those that are hidden. */
export function tabsOf({ order, files }: Contents): Tab[] {
  const last = order.lastIndexOf("code");
  let next = 0;
  return order.flatMap((tool, index): Tab[] => {
    if (tool !== "code") return [{ tool }];
    const here = files.slice(next, index === last ? undefined : next + 1);
    next += here.length;
    return here.map((file) => ({ tool, file }));
  });
}

/** Puts a tab before the one at `at`, or last. */
export function moveTab(contents: Contents, key: string, at: number): Partial<Contents> {
  const tabs = tabsOf(contents);
  const from = tabs.findIndex((tab) => keyOfTab(tab) === key);
  const tab = tabs[from];
  if (!tab) return {};
  const moved = tabs.toSpliced(from, 1).toSpliced(at > from ? at - 1 : at, 0, tab);
  const files = moved.flatMap(({ file }) => (file === undefined ? [] : [file]));
  return { files, order: complete(moved.map(({ tool }) => tool)) };
}

/** Every fixed part has one place, and files have at least one. */
function complete(order: Tool[]): Tool[] {
  const all = order.filter((tool, index) => tool === "code" || order.indexOf(tool) === index);
  if (!all.includes("tree")) all.unshift("tree");
  if (!all.includes("chat")) all.splice(all.indexOf("tree") + 1, 0, "chat");
  if (!all.includes("terminal")) all.push("terminal");
  if (!all.includes("code")) {
    const end = all.at(-1) === "terminal" ? all.length - 1 : all.length;
    all.splice(end, 0, "code");
  }
  return all;
}

/** The visible parts from start to end, and the one below them. */
export function placed({ order, tools, under }: Contents): { beside: Tool[]; under: Tool | null } {
  const shown = order.filter((tool, index) => tools.includes(tool) && order.indexOf(tool) === index);
  if (!under || !shown.includes(under) || shown.length === 1) return { beside: shown, under: null };
  return { beside: shown.filter((tool) => tool !== under), under };
}

/** Makes what a pane shows consistent after a change. */
export function settle(leaf: Leaf): Leaf {
  let tools = leaf.tools.filter((tool) => tool !== "code" || leaf.files.length > 0);
  const hidden = leaf.hidden.filter((tool) => !tools.includes(tool));
  if (!tools.length) {
    const usual = (["chat", "tree", "terminal"] as const).find((tool) => !hidden.includes(tool));
    tools = leaf.files.length ? ["code"] : usual ? [usual] : [];
  }
  return { ...leaf, tools, hidden };
}

export function newLeaf(contents: Partial<Contents>): Leaf {
  return settle({ ...empty(), ...contents, id: crypto.randomUUID().slice(0, 8) });
}

export function leaves(node: Node | null): Leaf[] {
  if (!node) return [];
  return isSplit(node) ? node.items.flatMap(leaves) : [node];
}

export function measure(root: Node | null): { panes: Map<string, Rect>; bars: Bar[] } {
  const panes = new Map<string, Rect>();
  const bars: Bar[] = [];
  const visit = (node: Node, rect: Rect, path: number[]) => {
    if (!isSplit(node)) {
      panes.set(node.id, rect);
      return;
    }
    const row = node.dir === "row";
    let at = row ? rect.x : rect.y;
    const span = row ? rect.w : rect.h;
    node.items.forEach((item, index) => {
      const size = span * (node.sizes[index] ?? 0);
      if (index > 0) {
        const place = row ? { ...rect, x: at, w: 0 } : { ...rect, y: at, h: 0 };
        bars.push({ ...place, path, index, dir: node.dir, span });
      }
      const part = row ? { ...rect, x: at, w: size } : { ...rect, y: at, h: size };
      visit(item, part, [...path, index]);
      at += size;
    });
  };
  if (root) visit(root, { x: 0, y: 0, w: 100, h: 100 }, []);
  return { panes, bars };
}

/** Puts a pane next to another one. "center" replaces what the other pane shows. */
export function insert(root: Node | null, target: string, edge: Edge, leaf: Leaf): Node {
  if (!root) return leaf;
  if (!isSplit(root)) {
    if (root.id !== target) return root;
    if (edge === "center") return { ...leaf, id: root.id };
    const first = edge === "left" || edge === "top";
    return {
      dir: edge === "left" || edge === "right" ? "row" : "column",
      sizes: [0.5, 0.5],
      items: first ? [leaf, root] : [root, leaf],
    };
  }
  const at = root.items.findIndex((item) => !isSplit(item) && item.id === target);
  const along = root.dir === "row" ? ["left", "right"] : ["top", "bottom"];
  if (at >= 0 && along.includes(edge)) {
    const half = (root.sizes[at] ?? 0) / 2;
    const place = edge === along[0] ? at : at + 1;
    const items = root.items.toSpliced(place, 0, leaf);
    // Equal panes stay equal. Sizes the user has chosen are left alone.
    const equal = root.sizes.every((size) => Math.abs(size * root.sizes.length - 1) < 0.02);
    const sizes = equal
      ? items.map(() => 1 / items.length)
      : root.sizes.with(at, half).toSpliced(place, 0, half);
    return { ...root, items, sizes };
  }
  return { ...root, items: root.items.map((item) => insert(item, target, edge, leaf)) };
}

export function remove(root: Node | null, id: string): Node | null {
  if (!root) return null;
  if (!isSplit(root)) return root.id === id ? null : root;
  const items: Node[] = [];
  const sizes: number[] = [];
  root.items.forEach((item, index) => {
    const rest = remove(item, id);
    if (!rest) return;
    items.push(rest);
    sizes.push(root.sizes[index] ?? 0);
  });
  if (items.length <= 1) return items[0] ?? null;
  const total = sizes.reduce((sum, size) => sum + size, 0);
  return { ...root, items, sizes: sizes.map((size) => size / total) };
}

/** Changes what a pane shows. */
export function put(root: Node | null, id: string, change: Partial<Contents>): Node | null {
  if (!root) return null;
  if (!isSplit(root)) return root.id === id ? settle({ ...root, ...change, id }) : root;
  return { ...root, items: root.items.map((item) => put(item, id, change) ?? item) };
}

/** Moves the bar before `index` in the split at `path` by a share of that split. */
export function resize(root: Node, path: number[], index: number, by: number): Node {
  if (!isSplit(root)) return root;
  const [next, ...rest] = path;
  if (next !== undefined) {
    const child = root.items[next];
    return child ? { ...root, items: root.items.with(next, resize(child, rest, index, by)) } : root;
  }
  const before = root.sizes[index - 1];
  const after = root.sizes[index];
  if (before === undefined || after === undefined) return root;
  const both = before + after;
  if (both < 2 * MIN_SHARE) return root;
  const size = Math.min(Math.max(before + by, MIN_SHARE), both - MIN_SHARE);
  return { ...root, sizes: root.sizes.with(index - 1, size).with(index, both - size) };
}

/** Reads a saved layout, which may be missing or from another version. */
export function read(value: unknown): Node | null {
  if (typeof value !== "object" || value === null) return null;
  const node = value as Partial<Leaf & Split>;
  if (Array.isArray(node.items)) {
    const items = node.items.map(read).filter((item) => item !== null);
    if (items.length <= 1) return items[0] ?? null;
    const sizes = Array.isArray(node.sizes) ? node.sizes.map(Number) : [];
    const good = sizes.length === items.length && sizes.every((size) => size > 0 && size < 1);
    return {
      dir: node.dir === "column" ? "column" : "row",
      sizes: good ? sizes : items.map(() => 1 / items.length),
      items,
    };
  }
  if (typeof node.id !== "string") return null;
  const text = (value: unknown) => (typeof value === "string" ? value : null);
  const share = (value: unknown, usual: number) =>
    typeof value === "number" && value > 0.05 && value < 0.95 ? value : usual;
  const usual = empty();
  const some = (value: unknown): Tool[] =>
    Array.isArray(value) ? value.filter((tool) => TOOLS.includes(tool as Tool)) : [];
  const tools = TOOLS.filter((tool) => some(node.tools).includes(tool));
  const hidden = Array.isArray(node.hidden) ? some(node.hidden) : usual.hidden;
  const widths = { ...usual.widths };
  for (const tool of TOOLS) {
    const width = Number(node.widths?.[tool]);
    if (tool === "tree" ? width >= 100 && width < 2000 : width > 0.05 && width < 20) {
      widths[tool] = width;
    }
  }
  const files = (Array.isArray(node.files) ? node.files : [])
    .filter((file) => typeof file === "string")
    .slice(0, MAX_FILES);
  return settle({
    id: node.id,
    session: text(node.session),
    project: text(node.project),
    tools: tools.length || hidden.length ? tools : usual.tools,
    hidden: [...new Set(hidden)],
    order: complete(some(node.order).slice(0, MAX_FILES + TOOLS.length)),
    under: node.under === null ? null : (some([node.under])[0] ?? usual.under),
    terminal: typeof node.terminal === "number" ? node.terminal : null,
    files,
    file: files.find((file) => file === node.file) ?? files[0] ?? null,
    preview: files.find((file) => file === node.preview) ?? null,
    widths,
    above: share(node.above, usual.above),
  });
}
