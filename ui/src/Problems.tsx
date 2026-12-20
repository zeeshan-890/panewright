// Errors and warnings of a project, places that a server found, and the state of servers.
import { For, Show, createMemo, createSignal } from "solid-js";

import { paneOf } from "./actions";
import { type Stop, NAMES, fixWithClaude, goTo, problemFiles, serverOf } from "./code";
import { type Place, folderOf, keyOf, nameOf, openFile, remembered, treeProject } from "./files";
import type { CodePlace } from "./generated/CodePlace";
import type { LanguageServer } from "./generated/LanguageServer";
import type { Problem } from "./generated/Problem";
import { Icon, IconButton, Menu, type MenuItem, Picker, Virtual, openMenu } from "./parts";
import { attempt } from "./store";
import { memory, plain, t } from "./text";

type Row =
  | { kind: "file"; place: Place; problems: Problem[] }
  | { kind: "problem"; place: Place; problem: Problem };

const [folded, setFolded] = createSignal<ReadonlySet<string>>(new Set());

export function ProblemsView() {
  const id = () => treeProject()?.id ?? "";
  const files = createMemo(() => problemFiles(id()));
  const rows = createMemo(() =>
    files().flatMap(({ project, path, problems }): Row[] => {
      const place = { project, path };
      const head: Row = { kind: "file", place, problems };
      if (folded().has(keyOf(place))) return [head];
      return [head, ...problems.map((problem): Row => ({ kind: "problem", place, problem }))];
    }),
  );
  const fold = (key: string) => {
    const next = new Set(folded());
    if (!next.delete(key)) next.add(key);
    setFolded(next);
  };
  const go = ({ place, problem }: Extract<Row, { kind: "problem" }>, beside: boolean) => {
    const { line, column } = problem.span.from;
    openFile(place, { line: line + 1, column, focus: true, beside });
  };
  const fixes = (place: Place, problems: Problem[]): MenuItem[] => [
    { label: t("fixWithClaude"), run: () => fixWithClaude(place, problems) },
  ];
  return (
    <>
      <div class="side-title">
        {t("problems")}
        <span class="space" />
        <span class="faint" dir="auto">
          {treeProject()?.name}
        </span>
      </div>
      <Show when={rows().length} fallback={<p class="empty">{t("noProblems")}</p>}>
        <div class="search-results">
          <Virtual rows={rows()}>
            {(row) =>
              row.kind === "file" ? (
                <div class="tree-row with-actions" onContextMenu={(event) => openMenu(event, fixes(row.place, row.problems))}>
                  <button
                    type="button"
                    class="row-main"
                    title={row.place.path}
                    aria-expanded={!folded().has(keyOf(row.place))}
                    onClick={() => fold(keyOf(row.place))}
                  >
                    <Icon name="chevron" />
                    <span class="tree-name">{nameOf(row.place.path)}</span>
                    <span class="target faint">{folderOf(row.place.path)}</span>
                  </button>
                  <IconButton icon="spark" label={t("fixWithClaude")} onClick={() => fixWithClaude(row.place, row.problems)} />
                  <span class="badge quiet">{row.problems.length}</span>
                </div>
              ) : (
                <button
                  type="button"
                  class="tree-row found-line"
                  title={`${row.problem.text}\n${row.problem.source}`}
                  onClick={(event) => go(row, event.ctrlKey)}
                  onContextMenu={(event) => openMenu(event, fixes(row.place, [row.problem]))}
                >
                  <span class={`severity ${row.problem.severity}`}>
                    <Icon name={row.problem.severity === "error" ? "error" : "warning"} />
                  </span>
                  <span class="target" dir="ltr">
                    {plain(row.problem.text.split("\n")[0] ?? "")}
                  </span>
                  <span class="faint">{row.problem.span.from.line + 1}</span>
                </button>
              )
            }
          </Virtual>
        </div>
      </Show>
    </>
  );
}

/** Definitions or references to choose from. */
export function PlacesDialog(props: {
  title: string;
  project: string;
  places: CodePlace[];
  from: Stop;
  onDone: () => void;
}) {
  return (
    <Picker
      label={props.title}
      limit={1000}
      onDone={props.onDone}
      items={props.places.map(({ path, span, line }) => ({
        label: plain(line || nameOf(path)),
        note: `${plain(path)}:${span.from.line + 1}`,
        run: () => {
          const { line, column } = span.from;
          const pane = paneOf(props.project)?.id;
          goTo({ project: props.project, path, line: line + 1, column }, props.from, pane ? {} : { beside: true });
        },
      }))}
    />
  );
}

// ----- the state of a server -----

const restart = ({ project, language }: LanguageServer) =>
  void attempt({ call: "restartServer", project, language });
const install = ({ project, language }: LanguageServer) =>
  void attempt({ call: "installServer", project, language });

/** In the line below a file: its language, and what the server for it does. */
export function ServerState(props: { place: Place; name: string }) {
  const server = () => serverOf(props.place);
  const now = () => {
    const { phase, note } = server()!;
    if (phase === "ready") return note ? `${props.name}: ${note}` : props.name;
    if (phase === "asleep") return props.name;
    return `${props.name}: ${t(`server_${phase}`)}`;
  };
  const items = (): MenuItem[] => {
    const one = server();
    if (!one) return [];
    const size = one.memoryMb ? ` · ${memory(one.memoryMb)}` : "";
    const head: MenuItem = { heading: true, label: `${t("languageServer")}${size}` };
    if (one.phase === "installing") return [head, { heading: true, label: one.note ?? "" }];
    if (one.phase === "missing") {
      const label = one.note ? t("installServer", { command: one.note }) : t("installYourself");
      return [head, { label, disabled: !one.note, run: () => install(one) }, { label: t("lookAgain"), run: () => restart(one) }];
    }
    const failed: MenuItem[] = one.phase === "failed" ? [{ heading: true, label: one.note ?? "" }] : [];
    return [head, ...failed, { label: t("restartServer"), run: () => restart(one) }];
  };
  return (
    <Show when={server()} fallback={<span>{props.name}</span>}>
      <Menu label={t("languageServer")} class={`status-pick ${server()?.phase}`} items={items}>
        {plain(now())}
      </Menu>
    </Show>
  );
}

const [declined, setDeclined] = remembered<string>("noServerFor", "");
/** Languages where the server matters enough to ask about it. */
const WORTH = ["rust", "typescript", "python"];

/** Offers to install a missing server, until the user says no. */
export function ServerOffer(props: { place: Place }) {
  const missing = () => {
    const server = serverOf(props.place);
    if (server?.phase !== "missing" || !server.note || !WORTH.includes(server.language)) return undefined;
    return declined().split(" ").includes(server.language) ? undefined : server;
  };
  return (
    <Show when={missing()}>
      {(server) => (
        <div class="file-notice" role="status">
          <span dir="auto">{t("serverMissing", { name: NAMES[server().language] ?? "" })}</span>
          <div class="buttons">
            <button type="button" class="primary" title={server().note ?? ""} onClick={() => install(server())}>
              {t("install")}
            </button>
            <button type="button" onClick={() => setDeclined(`${declined()} ${server().language}`.trim())}>
              {t("notNow")}
            </button>
          </div>
        </div>
      )}
    </Show>
  );
}

/** The number of problems of a file or project, with a sign for each kind. */
export function ProblemCount(props: { errors: number; warnings: number }) {
  return (
    <span class="problem-count">
      <For each={[["error", props.errors], ["warning", props.warnings]] as const}>
        {([kind, count]) => (
          <>
            <Icon name={kind} />
            {count}
          </>
        )}
      </For>
    </span>
  );
}
