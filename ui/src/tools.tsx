// How tool calls are named and shown, both in conversations and in approvals.
import { For, Match, Show, Switch, createMemo } from "solid-js";

import type { Item } from "./generated/Item";
import { Markdown, openFrom } from "./Markdown";
import { plain, t } from "./text";

export type Input = Record<string, unknown>;
export const asInput = (value: unknown): Input =>
  typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Input) : {};
export const word = (value: unknown) => (typeof value === "string" ? value : "");

/** `mcp__server__tool` becomes `server: tool`. */
export function toolName(name: string): string {
  const [, server, ...tool] = name.startsWith("mcp__") ? name.split("__") : [];
  return server ? `${server}: ${tool.join("__")}` : name;
}

const KINDS: Record<string, readonly [icon: string, hue: string]> = {
  Bash: ["terminal", "green"], PowerShell: ["terminal-powershell", "blue"], Read: ["eye", "blue"],
  Write: ["new-file", "orange"], Edit: ["edit", "orange"], NotebookEdit: ["notebook", "orange"],
  Grep: ["search", "purple"], Glob: ["list-filter", "purple"], WebFetch: ["globe", "teal"],
  WebSearch: ["globe", "teal"], Agent: ["organization", "pink"], Task: ["organization", "pink"],
  TodoWrite: ["checklist", "yellow"], AskUserQuestion: ["question", "yellow"], Skill: ["sparkle", "pink"],
};

export type AgentRow = { id: string; title: string; state: "working" | "done" | "failed" };

/** The sub-agents that a conversation has started, oldest first. */
export function agentsIn(items: readonly Item[] | undefined): AgentRow[] {
  const rows: AgentRow[] = [];
  for (const { body } of items ?? []) {
    if (body.kind !== "tool" || (body.name !== "Agent" && body.name !== "Task")) continue;
    const input = asInput(body.input);
    const title = word(input.description) || word(input.subagent_type) || body.name;
    rows.push({ id: body.id, title, state: body.output === null ? "working" : body.failed ? "failed" : "done" });
  }
  return rows;
}

/** The codicon and colour of a tool. */
export function toolKind(name: string): readonly [icon: string, hue: string] {
  const known = Object.hasOwn(KINDS, name) ? KINDS[name] : undefined;
  return known ?? (name.startsWith("mcp__") ? ["plug", "teal"] : ["tools", "grey"]);
}

export function toolTarget(input: Input): string {
  const keys = ["description", "file_path", "notebook_path", "command", "pattern", "query", "url"];
  for (const key of [...keys, "skill", "path", "prompt"]) {
    const value = word(input[key]);
    if (!value) continue;
    const line = value.split("\n", 1)[0] ?? "";
    return plain(key.endsWith("_path") ? (line.split(/[\\/]/).at(-1) ?? line) : line);
  }
  return "";
}

type Line = { kind: "same" | "old" | "new"; text: string };

/** Line by line comparison. Very large edits are shown as removed and added text. */
export function compare(before: string, after: string): Line[] {
  const old = before ? before.split("\n") : [];
  const now = after ? after.split("\n") : [];
  let start = 0;
  while (start < old.length && start < now.length && old[start] === now[start]) start++;
  let end = 0;
  while (
    end < old.length - start &&
    end < now.length - start &&
    old.at(-1 - end) === now.at(-1 - end)
  )
    end++;
  const a = old.slice(start, old.length - end);
  const b = now.slice(start, now.length - end);
  const same = (text: string): Line => ({ kind: "same", text });
  const middle: Line[] = [];
  if (a.length * b.length > 250_000) {
    middle.push(...a.map((text): Line => ({ kind: "old", text })));
    middle.push(...b.map((text): Line => ({ kind: "new", text })));
  } else {
    // Longest common subsequence, filled from the end.
    const width = b.length + 1;
    const common = new Uint16Array((a.length + 1) * width);
    const at = (i: number, j: number) => common[i * width + j] ?? 0;
    for (let i = a.length - 1; i >= 0; i--) {
      for (let j = b.length - 1; j >= 0; j--) {
        common[i * width + j] =
          a[i] === b[j] ? at(i + 1, j + 1) + 1 : Math.max(at(i + 1, j), at(i, j + 1));
      }
    }
    let i = 0;
    let j = 0;
    while (i < a.length || j < b.length) {
      if (i < a.length && j < b.length && a[i] === b[j]) {
        middle.push(same(a[i++]!));
        j++;
      } else if (i < a.length && (j >= b.length || at(i + 1, j) >= at(i, j + 1))) {
        middle.push({ kind: "old", text: a[i++]! });
      } else {
        middle.push({ kind: "new", text: b[j++]! });
      }
    }
  }
  return [...old.slice(0, start).map(same), ...middle, ...now.slice(now.length - end).map(same)];
}

type Change = { before: string; after: string };
/** The changes in an edit, or null for tools that do not edit files. */
export function changesOf(name: string, input: Input): Change[] | null {
  if (name === "Write") return [{ before: "", after: word(input.content) }];
  if (name === "Edit") return [{ before: word(input.old_string), after: word(input.new_string) }];
  if (name === "MultiEdit" && Array.isArray(input.edits)) {
    return input.edits.map(asInput).map((edit) => {
      return { before: word(edit.old_string), after: word(edit.new_string) };
    });
  }
  if (name === "NotebookEdit") return [{ before: "", after: word(input.new_source) }];
  return null;
}

const MAX_LINES = 1500;

export function Diff(props: { changes: Change[] }) {
  const lines = createMemo(() =>
    props.changes.flatMap((change) => compare(change.before, change.after)).slice(0, MAX_LINES),
  );
  return (
    <div class="diff" dir="ltr">
      <For each={lines()}>
        {(line) => (
          <div class={line.kind}>
            <span class="sign">{{ same: " ", old: "−", new: "+" }[line.kind]}</span>
            {plain(line.text) || " "}
          </div>
        )}
      </For>
    </div>
  );
}

export function changeCount(changes: Change[]): { added: number; removed: number } {
  const lines = changes.flatMap((change) => compare(change.before, change.after));
  return {
    added: lines.filter((line) => line.kind === "new").length,
    removed: lines.filter((line) => line.kind === "old").length,
  };
}

type Todo = { content: string; status: string };
export function todosOf(name: string, input: Input): Todo[] | null {
  if (name !== "TodoWrite" || !Array.isArray(input.todos)) return null;
  return input.todos.map(asInput).map((todo) => {
    return { content: word(todo.content), status: word(todo.status) };
  });
}

export function Todos(props: { list: Todo[] }) {
  return (
    <ul class="todos">
      <For each={props.list}>
        {(todo) => (
          <li class={todo.status} dir="auto">
            <span class="box">
              {todo.status === "completed" ? "✓" : todo.status === "in_progress" ? "›" : ""}
            </span>
            {todo.content}
          </li>
        )}
      </For>
    </ul>
  );
}

/** The file that a tool reads or changes. */
export const toolFile = (input: Input) => word(input.file_path) || word(input.notebook_path);

/** What a tool is about to do or did, in full. */
export function ToolInput(props: { name: string; input: Input }) {
  const changes = () => changesOf(props.name, props.input);
  const todos = () => todosOf(props.name, props.input);
  const path = () => toolFile(props.input);
  const command = () => word(props.input.command);
  const rest = () => Object.entries(props.input).filter(([, value]) => value !== null);
  return (
    <Switch
      fallback={
        <dl class="fields">
          <For each={rest()}>
            {([key, value]) => (
              <>
                <dt>{key}</dt>
                <dd dir="auto">
                  {plain(typeof value === "string" ? value : JSON.stringify(value, null, 2))}
                </dd>
              </>
            )}
          </For>
        </dl>
      }
    >
      <Match when={todos()}>{(list) => <Todos list={list()} />}</Match>
      <Match when={word(props.input.plan)}>{(plan) => <Markdown text={plan()} />}</Match>
      <Match when={changes()}>
        {(list) => (
          <>
            <button
              type="button"
              class="path link"
              dir="ltr"
              onClick={(event) => openFrom(event.currentTarget, path())}
            >
              {plain(path())}
            </button>
            <Diff changes={list()} />
          </>
        )}
      </Match>
      <Match when={command()}>
        <pre class="command" dir="ltr">
          {plain(command())}
        </pre>
      </Match>
    </Switch>
  );
}

export function ToolOutput(props: { text: string; failed: boolean }) {
  return (
    <Show when={props.text.trim()} fallback={<div class="faint">{t("noOutput")}</div>}>
      <pre class="output" classList={{ failed: props.failed }} dir="auto">
        {plain(props.text)}
      </pre>
    </Show>
  );
}
