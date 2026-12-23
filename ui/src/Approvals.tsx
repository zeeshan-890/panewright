// One list with everything Claude asks for, from all projects.
import { For, Match, Show, Switch, createEffect, createMemo, createSignal, on } from "solid-js";

import { DesktopCard, MissedCard, missedPrompts, otherNeeds } from "./Control";
import { Markdown } from "./Markdown";
import { showSession } from "./actions";
import type { Answer } from "./generated/Answer";
import type { Approval } from "./generated/Approval";
import type { Profile } from "./generated/Profile";
import type { Session } from "./generated/Session";
import { IconButton } from "./parts";
import {
  approvalsOpen,
  attempt,
  clock,
  project,
  sessionTitle,
  setApprovalsOpen,
  state,
} from "./store";
import { elapsed, plain, t } from "./text";
import { ToolInput, asInput, toolName, word } from "./tools";

type Started = { name: string; folder: string; cloneUrl: string; task: string; profile: string };

/** The projects of a plan from the central session, or nothing for any other request. */
function startedProjects(tool: string, input: Record<string, unknown>): Started[] | undefined {
  if (tool !== "mcp__conductor__start_projects" || !Array.isArray(input.projects)) return undefined;
  const text = (value: unknown) => (typeof value === "string" ? value : "");
  return input.projects.map((item: Record<string, unknown>) => ({
    name: text(item?.name),
    folder: text(item?.folder),
    cloneUrl: text(item?.clone_url),
    task: text(item?.task),
    profile: text(item?.profile) || "ask",
  }));
}

/** What the central session will do, as a list the user reads before one answer. */
function StartPlan(props: { list: Started[] }) {
  return (
    <div class="start-plan">
      <p>{t("startPlanTitle")}</p>
      <For each={props.list}>
        {(one) => (
          <div class="start-one">
            <b dir="auto">{plain(one.name || one.folder)}</b>
            <code dir="ltr">{plain(one.folder)}</code>
            <Show when={one.cloneUrl}>
              <span class="faint" dir="ltr">
                {t("startPlanClone")}: {plain(one.cloneUrl)}
              </span>
            </Show>
            <span class="start-task" dir="auto">
              {one.task ? plain(one.task) : t("startPlanOnly")}
            </span>
            <span class="pill">{one.profile}</span>
          </div>
        )}
      </For>
    </div>
  );
}

type Waiting = { session: Session; approval: Approval };
export const waiting = () =>
  state.sessions
    .flatMap((session) => session.approvals.map((approval): Waiting => ({ session, approval })))
    .sort((a, b) => a.approval.since - b.approval.since);

type Question = { question: string; options: { label: string; note: string }[]; many: boolean };

function questionsOf(approval: Approval): Question[] | null {
  const list = asInput(approval.input).questions;
  if (approval.tool !== "AskUserQuestion" || !Array.isArray(list)) return null;
  return list.map(asInput).map((question) => ({
    question: word(question.question),
    many: question.multiSelect === true,
    options: (Array.isArray(question.options) ? question.options : []).map(asInput).map((option) => {
      return { label: word(option.label), note: word(option.description) };
    }),
  }));
}

function Questions(props: { questions: Question[]; onAnswer: (answers: Record<string, string>) => void }) {
  const [picked, setPicked] = createSignal<Record<string, string[]>>({});
  const [other, setOther] = createSignal<Record<string, string>>({});
  const answerTo = (question: string) =>
    [...(picked()[question] ?? []), (other()[question] ?? "").trim()].filter(Boolean).join(", ");
  const complete = () => props.questions.every((question) => answerTo(question.question));
  const pick = (question: Question, label: string) => {
    const now = picked()[question.question] ?? [];
    const next = now.includes(label)
      ? now.filter((other) => other !== label)
      : question.many
        ? [...now, label]
        : [label];
    setPicked({ ...picked(), [question.question]: next });
    if (!question.many) setOther({ ...other(), [question.question]: "" });
  };
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (!complete()) return;
        props.onAnswer(
          Object.fromEntries(props.questions.map((q) => [q.question, answerTo(q.question)])),
        );
      }}
    >
      <For each={props.questions}>
        {(question) => (
          <fieldset>
            <legend dir="auto">{question.question}</legend>
            <For each={question.options}>
              {(option) => (
                <label class="option">
                  <input
                    type={question.many ? "checkbox" : "radio"}
                    name={question.question}
                    checked={(picked()[question.question] ?? []).includes(option.label)}
                    onChange={() => pick(question, option.label)}
                  />
                  <span dir="auto">
                    {option.label}
                    <Show when={option.note}>
                      <span class="menu-note">{option.note}</span>
                    </Show>
                  </span>
                </label>
              )}
            </For>
            <input
              type="text"
              dir="auto"
              placeholder={t("other")}
              value={other()[question.question] ?? ""}
              onInput={(event) => {
                setOther({ ...other(), [question.question]: event.currentTarget.value });
                if (!question.many) setPicked({ ...picked(), [question.question]: [] });
              }}
            />
          </fieldset>
        )}
      </For>
      <div class="buttons">
        <button type="submit" class="primary" disabled={!complete()}>
          {t("answer")}
        </button>
      </div>
    </form>
  );
}

/** When a card disappears the next one moves up. Clicks in that moment were meant for the old one. */
let movedAt = 0;
const SETTLE = 400;

function Card(props: { request: string }) {
  let card!: HTMLElement;
  const found = createMemo((before: Waiting | undefined) => {
    return waiting().find((item) => item.approval.request === props.request) ?? before;
  });
  const [reason, setReason] = createSignal("");
  const [sent, setSent] = createSignal(false);

  const decide = async (answer: Answer, profile?: Profile) => {
    const item = found();
    if (!item || sent() || performance.now() - movedAt < SETTLE) return;
    setSent(true);
    const { session } = item;
    const next = card.nextElementSibling ?? card.previousElementSibling;
    const request = props.request;
    const done = await attempt({ call: "decide", session: session.id, request, answer });
    if (done === undefined) return setSent(false);
    if (next instanceof HTMLElement && card.contains(document.activeElement)) next.focus();
    if (profile) await attempt({ call: "setProfile", project: session.project, profile });
  };
  type Input = Extract<Answer, { kind: "allow" }>["input"];
  const allow = (always = false, input: Input = null, profile?: Profile) =>
    void decide({ kind: "allow", always, input }, profile);
  const deny = () => void decide({ kind: "deny", message: reason() });

  const key = (event: KeyboardEvent) => {
    if (event.target !== card) return;
    const step = { ArrowDown: card.nextElementSibling, ArrowUp: card.previousElementSibling }[event.key];
    if (step instanceof HTMLElement) step.focus();
  };

  return (
    <Show when={found()}>
      {(item) => {
        const approval = () => item().approval;
        const input = () => asInput(approval().input);
        const questions = createMemo(() => questionsOf(approval()));
        const isPlan = () => approval().tool === "ExitPlanMode";
        return (
          <article
            ref={card}
            class="card"
            classList={{ sent: sent() }}
            tabindex="0"
            data-approval={props.request}
            data-session={item().session.id}
            onKeyDown={key}
          >
            <button type="button" class="card-from" onClick={() => showSession(item().session.id)}>
              <b dir="auto">{project(item().session.project)?.name}</b>
              <span class="target" dir="auto">
                {sessionTitle(item().session)}
              </span>
              <span class="faint">{elapsed(clock() - approval().since)}</span>
            </button>
            <p class="card-what">
              <Switch
                fallback={
                  <>
                    Claude {t("wants")} <b dir="ltr">{toolName(approval().tool)}</b>
                  </>
                }
              >
                <Match when={questions()}>Claude {t("asks")}</Match>
                <Match when={isPlan()}>Claude {t("planReady")}</Match>
              </Switch>
            </p>
            <Show
              when={!questions()}
              fallback={
                <Questions
                  questions={questions() ?? []}
                  onAnswer={(answers) => allow(false, { ...input(), answers } as never)}
                />
              }
            >
              <Show when={word(input().description) && word(input().command)}>
                <p class="faint" dir="auto">
                  {plain(word(input().description))}
                </p>
              </Show>
              <div class="card-input">
                <Show
                  when={isPlan()}
                  fallback={
                    <Show
                      when={startedProjects(approval().tool, input())}
                      fallback={<ToolInput name={approval().tool} input={input()} />}
                    >
                      {(list) => <StartPlan list={list()} />}
                    </Show>
                  }
                >
                  <Markdown text={word(input().plan)} />
                </Show>
              </div>
              <Show when={approval().reason}>
                <p class="faint" dir="auto">
                  {approval().reason}
                </p>
              </Show>
              <input
                type="text"
                dir="auto"
                placeholder={t(isPlan() ? "planComment" : "denyReason")}
                value={reason()}
                onInput={(event) => setReason(event.currentTarget.value)}
                onKeyDown={(event) => event.key === "Enter" && !event.isComposing && deny()}
              />
              <div class="buttons">
                <Show
                  when={isPlan()}
                  fallback={
                    <>
                      <button type="button" class="primary" onClick={() => allow()}>
                        {t("allow")}
                      </button>
                      <Show when={approval().canAlways}>
                        <button type="button" onClick={() => allow(true)}>
                          {t("always")}
                        </button>
                      </Show>
                      <button type="button" onClick={deny}>
                        {t("deny")}
                      </button>
                    </>
                  }
                >
                  <button type="button" class="primary" onClick={() => allow(false, null, "edits")}>
                    {t("approvePlanEdits")}
                  </button>
                  <button type="button" onClick={() => allow(false, null, "ask")}>
                    {t("approvePlanAsk")}
                  </button>
                  <button type="button" onClick={deny}>
                    {t("keepPlanning")}
                  </button>
                </Show>
              </div>
            </Show>
          </article>
        );
      }}
    </Show>
  );
}

export function Approvals() {
  const requests = createMemo(() => waiting().map((item) => item.approval.request), [], {
    equals: (a, b) => a.join() === b.join(),
  });
  createEffect(
    on(requests, (now, before) => {
      if (before?.some((request) => !now.includes(request))) movedAt = performance.now();
      // The list closes by itself once everything is answered.
      if (before?.length && !now.length) setApprovalsOpen(false);
      return now;
    }),
  );
  const count = () => requests().length + otherNeeds();
  return (
    <Show when={count() || approvalsOpen()}>
      <aside class="approvals" aria-label={t("approvals")}>
        <div class="side-title">
          {t("approvals")}
          <Show when={count()}>
            <span class="badge">{count()}</span>
          </Show>
          <span class="space" />
          <Show when={!count()}>
            <IconButton icon="close" label={t("close")} onClick={() => setApprovalsOpen(false)} />
          </Show>
        </div>
        <div class="cards">
          <DesktopCard />
          <For each={requests()}>{(request) => <Card request={request} />}</For>
          <For each={missedPrompts()}>{(prompt) => <MissedCard prompt={prompt} />}</For>
          <Show when={!count()}>
            <p class="empty">{t("noApprovals")}</p>
          </Show>
        </div>
      </aside>
    </Show>
  );
}
