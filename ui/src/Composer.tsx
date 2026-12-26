// The message box: writing, attaching, the + and / menus, model, voice and mode.
import { open } from "@tauri-apps/plugin-dialog";
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  on,
  onCleanup,
  onMount,
} from "solid-js";

import {
  attachable,
  clearSession,
  copyConversation,
  focusApproval,
  newSession,
  openPage,
  openTerminal,
  saveConversation,
  setProfile,
  toggleRemote,
} from "./actions";
import type { Details } from "./generated/Details";
import type { Image } from "./generated/Image";
import type { Profile } from "./generated/Profile";
import type { Session } from "./generated/Session";
import type { TakenBack } from "./generated/TakenBack";
import type { Topic } from "./generated/Topic";
import { Icon, IconButton, Menu, type MenuItem } from "./parts";
import { FileIcon } from "./fileIcons";
import { openLink } from "./Markdown";
import { agentsIn } from "./tools";
import { attempt, call, clock, conversations, project, setDialog, state, toast } from "./store";
import { type Key, elapsed, plain, said, t } from "./text";
import { chordOf, hint, isLetter, keysOf } from "./keys";
import {
  cancelDictation,
  dictating,
  hush,
  setSpeechOff,
  setTalking,
  speak,
  speaking,
  speechOff,
  speechSettings,
  startDictation,
  stopDictation,
  talking,
  voiceTyping,
} from "./voice";

const PROFILES: Profile[] = ["ask", "edits", "plan", "auto", "full"];
const MAX_IMAGES = 10;
const MAX_IMAGE = 5 * 1024 * 1024;
const MAX_FILES = 20;
/** A pause this long ends a spoken message. */
const SPOKEN_PAUSE = 2000;
/** A press of the microphone button or its key that lasts this long stops when let go. */
const HOLD = 500;
const DICTATION = {
  starting: "dictationStarting",
  listening: "dictationListening",
  finishing: "dictationFinishing",
} as const;

/**
 * A CLI that has only just started can answer with family names alone ("Opus", "Sonnet"),
 * and it is asked once. The full list, with versions, of any other session stands in then.
 */
const versioned = (models: Details["models"]) => models.some((model) => /\d/.test(model.name));
const [fullest, setFullest] = createSignal<Details["models"]>([]);
const modelsOf = (details: Details | null) => {
  const own = details?.models ?? [];
  return !own.length || versioned(own) || !fullest().length ? own : fullest();
};

function readImage(file: File): Promise<Image> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error);
    reader.onload = () => {
      const data = String(reader.result).split(",", 2)[1] ?? "";
      resolve({ mediaType: file.type, data });
    };
    reader.readAsDataURL(file);
  });
}

const quoted = (path: string) => `@${/\s/.test(path) ? `"${path}"` : path}`;
const baseName = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;

/** Attachments of sessions that left the screen, so that they are there again on return. */
const kept = new Map<string, { images: Image[]; files: string[] }>();

type Entry = {
  group: string;
  label: string;
  note?: string;
  checked?: boolean;
  /** Shows why it cannot be used. */
  disabled?: boolean;
  code?: boolean;
  run: () => void;
};

/** How much of the context is used, as a ring. */
function Ring(props: { percent: number }) {
  const length = 2 * Math.PI * 5.5;
  return (
    <svg class="ring" classList={{ high: props.percent >= 80 }} viewBox="0 0 16 16" aria-hidden="true">
      <circle cx="8" cy="8" r="5.5" />
      <circle
        class="used"
        cx="8"
        cy="8"
        r="5.5"
        stroke-dasharray={`${(props.percent / 100) * length} ${length}`}
      />
    </svg>
  );
}

export function MessageBox(props: { session: Session }) {
  let box!: HTMLTextAreaElement;
  let modelButton!: HTMLButtonElement;
  let list: HTMLDivElement | undefined;
  // The box belongs to one session; another session gets a new box.
  const id = props.session.id;
  const before = kept.get(id);
  kept.delete(id);
  const [text, setText] = createSignal(props.session.draft);
  const [images, setImages] = createSignal<Image[]>(before?.images ?? []);
  const [files, setFiles] = createSignal<string[]>(before?.files ?? []);
  const [details, setDetails] = createSignal<Details | null>(null);
  const [chosen, setChosen] = createSignal(0);
  /** The search of the / menu when it was opened with its button, or null. */
  const [menu, setMenu] = createSignal<string | null>(null);
  const [hidden, setHidden] = createSignal(false);
  const [caret, setCaret] = createSignal(0);
  const [found, setFound] = createSignal<string[]>([]);
  onCleanup(() => {
    if (images().length || files().length) kept.set(id, { images: images(), files: files() });
  });

  const profile = () => project(props.session.project)?.profile ?? "ask";
  const busy = () => ["running", "needsYou", "background"].includes(props.session.phase);
  const working = () => busy() || props.session.phase === "starting";
  const live = () => !["asleep", "crashed", "starting"].includes(props.session.phase);

  // Only a running CLI knows its models and commands, so asking for them wakes the session.
  let learning = false;
  const learn = async () => {
    if (learning) return;
    learning = true;
    for (let tries = 0; tries < 60 && learning; tries++) {
      const known = await attempt<Details>({ call: "details", session: id });
      if (!known) break;
      if (known.models.length) {
        setDetails(known);
        if (versioned(known.models)) setFullest(known.models);
        break;
      }
      if (tries === 0) await attempt({ call: "wake", session: id });
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
    learning = false;
  };
  onCleanup(() => (learning = false));
  // A session that is awake anyway can be asked for free.
  createEffect(on(live, (live) => live && void learn()));

  // ----- writing -----

  let saving: ReturnType<typeof setTimeout> | undefined;
  const edit = (value: string, at = value.length) => {
    setHidden(false);
    setText(value);
    setCaret(at);
    clearTimeout(saving);
    saving = setTimeout(() => void attempt({ call: "saveDraft", session: id, text: value }), 400);
  };
  onCleanup(() => {
    if (saving === undefined) return;
    clearTimeout(saving);
    void attempt({ call: "saveDraft", session: id, text: text() });
  });
  const moved = () => setCaret(box.selectionStart);

  /** Puts text in the box in place of `from` to the caret, or of the selection. */
  const insert = (added: string, from = box.selectionStart) => {
    const value = `${text().slice(0, from)}${added}${text().slice(box.selectionEnd)}`;
    edit(value, from + added.length);
    box.focus();
    box.setSelectionRange(from + added.length, from + added.length);
  };
  const compose = (value: string) => {
    edit(value);
    box.focus();
    box.setSelectionRange(value.length, value.length);
  };

  const attach = (paths: string[]) => {
    setFiles((list) => {
      const all = [...new Set([...list, ...paths])];
      if (all.length > MAX_FILES) toast(t("tooManyFiles", { n: MAX_FILES }), true);
      return all.slice(0, MAX_FILES);
    });
    box.focus();
  };
  const pickFiles = async () => {
    const paths = await open({ multiple: true, defaultPath: project(props.session.project)?.folder });
    if (paths) attach(paths);
  };
  const paste = async (event: ClipboardEvent) => {
    const pictures = [...(event.clipboardData?.files ?? [])].filter((file) => attachable(file.type));
    if (!pictures.length) return;
    event.preventDefault();
    for (const picture of pictures) {
      if (picture.size > MAX_IMAGE) toast(t("imageTooBig"), true);
      else if (images().length >= MAX_IMAGES) toast(t("tooManyImages"), true);
      else {
        const image = await readImage(picture);
        setImages((list) => [...list, image]);
      }
    }
  };

  const send = async () => {
    if (dictation()) cancelDictation();
    const own = /^\/([\w-]+)$/.exec(text().trim())?.[1];
    const ours = own && OWN_COMMANDS[own];
    if (ours) {
      edit("");
      return ours();
    }
    const message = { text: text(), images: images(), files: files() };
    const mentions = message.files.map(quoted).join(" ");
    const whole = [message.text.trimEnd(), mentions].filter(Boolean).join("\n\n");
    if (!whole.trim() && !message.images.length) return;
    clearTimeout(saving);
    saving = undefined;
    setText("");
    setImages([]);
    setFiles([]);
    try {
      await call({ call: "send", session: id, text: whole, images: message.images });
    } catch (error) {
      toast(String(error), true);
      // Give the message back, unless something new was typed meanwhile.
      if (text()) return;
      setText(message.text);
      setImages(message.images);
      setFiles(message.files);
    }
  };
  const interrupt = () => void attempt({ call: "interrupt", session: id });

  /** Takes messages out of the queue, and puts them in front of what is in the box if kept. */
  const takeBack = async (messages: string[], keep: boolean) => {
    const back: TakenBack[] = [];
    for (const message of messages) {
      const taken = await attempt<TakenBack | null>({ call: "takeBack", session: id, message });
      if (taken) back.push(taken);
      else if (taken === null) toast(t("tooLate"));
    }
    if (!keep || !back.length) return;
    compose([...back.map((one) => one.text), text()].filter((one) => one.trim()).join("\n"));
    setImages((list) => [...back.flatMap((one) => one.images), ...list]);
  };
  /** Stops the current step. Claude then reads the whole queue at once, like in the CLI. */
  const sendNow = async (message: string) => {
    if ((await attempt<boolean>({ call: "sendNow", session: id, message })) === false) toast(t("tooLate"));
  };

  // ----- talking -----

  const voiceOn = () => talking() === id;
  let pause: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => {
    clearTimeout(pause);
    if (!voiceOn()) return;
    setTalking(null);
    hush();
  });
  // ----- dictation -----

  const dictation = () => (dictating()?.session === id ? dictating()?.stage : undefined);
  /** Writes what is said at the caret, where each report replaces the one before. */
  const listen = () => {
    box.focus();
    let after = text().slice(box.selectionEnd);
    // A space keeps the words apart from what follows the caret.
    if (after && !/^[\s.,;:!?)]/.test(after)) after = ` ${after}`;
    let before = text().slice(0, box.selectionStart);
    if (before && !/\s$/.test(before)) before += " ";
    let written = text();
    void startDictation(id, (words) => {
      // Something else wrote into the box. Keep that, and stop.
      if (text() !== written) return cancelDictation();
      written = `${before}${words}${after}`;
      edit(written, before.length + words.length);
      box.setSelectionRange(before.length + words.length, before.length + words.length);
    });
  };
  const toggleDictation = () => (dictation() ? stopDictation() : listen());
  onCleanup(() => {
    if (dictation()) cancelDictation();
  });

  /** True while the press of the button that is under way has started the dictation. */
  let began = false;
  const pressMicrophone = (event: PointerEvent) => {
    began = event.button === 0 && !dictation();
    if (!began) return;
    listen();
    const since = event.timeStamp;
    addEventListener("pointerup", (up) => up.timeStamp - since >= HOLD && stopDictation(), {
      once: true,
    });
  };
  const clickMicrophone = () => {
    if (began) began = false;
    else toggleDictation();
  };

  let heldKey: { code: string; since: number } | null = null;
  /** Returns true if the key belonged to dictation. */
  const dictationKey = (event: KeyboardEvent) => {
    const chord = keysOf("dictate");
    if (chord && !isLetter(event) && chordOf(event) === chord) {
      if (!event.repeat) {
        heldKey = dictation() ? null : { code: event.code, since: event.timeStamp };
        toggleDictation();
      }
    } else if (event.key === "Escape" && dictation()) {
      stopDictation();
    } else return false;
    event.preventDefault();
    event.stopPropagation();
    return true;
  };
  const released = (event: KeyboardEvent) => {
    moved();
    if (!heldKey || (event.code !== heldKey.code && !/^(Control|Shift|Alt)$/.test(event.key))) return;
    if (event.timeStamp - heldKey.since >= HOLD) stopDictation();
    heldKey = null;
  };
  const toggleVoice = () => {
    if (voiceOn()) {
      setTalking(null);
      cancelDictation();
      return hush();
    }
    setTalking(id);
    toast(t("voiceOnNote"));
    listen();
  };
  createEffect(
    on(text, (value) => {
      clearTimeout(pause);
      if (!voiceOn() || !value.trim()) return;
      hush();
      pause = setTimeout(() => {
        // Sending closes the microphone, so that the answer is not heard as the next message.
        void send();
      }, SPOKEN_PAUSE);
    }, { defer: true }),
  );
  createEffect(
    on(
      () => props.session.turns,
      () => {
        if (!voiceOn()) return;
        const rows = conversations[id]?.items ?? [];
        const answer = rows.findLast((row) => row.body.kind === "text" && !row.parent)?.body;
        if (answer?.kind === "text") speak(answer.text, () => voiceOn() && listen());
      },
      { defer: true },
    ),
  );

  // ----- what the menus offer -----

  const page = (topic: Topic) => () => openPage(id, topic);
  const model = createMemo(() => {
    const current = props.session.model;
    const models = modelsOf(details());
    return (
      models.find((model) => model.value === (current ?? "default")) ??
      models.find((model) => model.value !== "default" && model.resolved === current)
    );
  });
  const modelName = () => model()?.name ?? version(props.session.model ?? "") ?? t("modelDefault");
  const effortName = (level: string) => said(`@effort_${level}`).replace("effort_", "");
  const fastProblem = () => {
    const known = details();
    if (known?.fastProblem) {
      if (known.fastProblem === "unknown") return t("fastNotNow");
      return known.fastProblem === "extra_usage_disabled"
        ? t("fastNeedsExtra")
        : t("fastUnavailable", { n: known.fastProblem.replaceAll("_", " ") });
    }
    return model() && !model()?.fast ? t("fastOtherModel") : undefined;
  };
  const setThinking = () =>
    void attempt({ call: "setThinking", session: id, on: !props.session.thinking });
  const setFast = () => void attempt({ call: "setFast", session: id, on: !props.session.fast });
  const setDesktop = () => {
    const on = !props.session.desktop;
    void attempt({ call: "setDesktop", session: id, on });
    if (on) toast(t(busy() ? "chromeSoon" : "desktopOn"));
  };
  const browse = () => {
    if (!props.session.chrome) {
      void attempt({ call: "setChrome", session: id, on: true });
      toast(t(busy() ? "chromeSoon" : "chromeOn"));
    }
    insert(t("browsePrompt"));
  };
  const mentionFile = () => insert(/(^|\s)$/.test(text().slice(0, box.selectionStart)) ? "@" : " @");
  const chooseModel = () => {
    void learn();
    modelButton.click();
  };

  const OWN_COMMANDS: Record<string, () => void> = {
    clear: () => clearSession(id),
    new: () => void newSession(props.session.project),
    resume: () => setDialog({ kind: "saved", project: props.session.project }),
    rewind: () => setDialog({ kind: "rewindTo", session: id }),
    rename: () => setDialog({ kind: "rename", session: id }),
    export: () => void saveConversation(id),
    copy: () => void copyConversation(id),
    context: page("context"),
    model: chooseModel,
    effort: chooseModel,
    fast: () => (fastProblem() ? toast(fastProblem() ?? "", true) : setFast()),
    usage: page("usage"),
    cost: page("usage"),
    status: page("status"),
    mcp: page("mcp"),
    hooks: page("hooks"),
    permissions: page("permissions"),
    memory: page("memory"),
    skills: page("skills"),
    agents: page("agents"),
    plugin: page("plugins"),
    plugins: page("plugins"),
    chrome: page("chrome"),
    desktop: () => setDesktop(),
    sandbox: page("sandbox"),
    "output-style": page("styles"),
    config: page("settings"),
    settings: page("settings"),
    login: () => void openTerminal(id, true),
    "remote-control": () => toggleRemote(id),
  };

  const actions = (): Entry[] => {
    const entry = (group: Key, label: string, run: () => void, rest: Partial<Entry> = {}): Entry => ({
      group: t(group),
      label,
      run,
      ...rest,
    });
    const problem = fastProblem();
    const fixed = model() && !model()?.thinkingOff;
    return [
      entry("groupContext", t("attachFile"), () => void pickFiles(), { note: t("attachFileNote") }),
      entry("groupContext", t("mentionFile"), mentionFile, { note: t("mentionFileNote") }),
      entry("groupContext", t("clearSession"), () => clearSession(id)),
      entry("groupContext", t("newSession"), () => void newSession(props.session.project)),
      entry("groupContext", t("savedConversations"), () =>
        setDialog({ kind: "saved", project: props.session.project }),
      ),
      entry("groupContext", t("rewind"), () => setDialog({ kind: "rewindTo", session: id }), {
        note: t("rewindNote"),
      }),
      entry("groupContext", t("rename"), () => setDialog({ kind: "rename", session: id })),
      entry("groupContext", t("copyConversation"), () => void copyConversation(id)),
      entry("groupContext", t("saveConversation"), () => void saveConversation(id)),
      entry("groupContext", t("contextUse"), page("context"), {
        note: props.session.context === null ? undefined : `${props.session.context}%`,
      }),
      entry("groupModel", t("switchModel"), chooseModel, { note: modelName() }),
      entry("groupModel", t("effort"), chooseModel, {
        note: props.session.effort ? effortName(props.session.effort) : undefined,
      }),
      entry("groupModel", t("thinkingSwitch"), setThinking, {
        checked: props.session.thinking,
        disabled: fixed && props.session.thinking,
        note: fixed ? t("thinkingFixed") : undefined,
      }),
      entry("groupModel", t("fastMode"), setFast, {
        checked: props.session.fast,
        disabled: !!problem,
        note: problem,
      }),
      entry("groupModel", t("usage"), page("usage")),
      entry("groupCustomise", t("styles"), page("styles")),
      entry("groupCustomise", t("mcp"), page("mcp")),
      entry("groupCustomise", t("hooks"), page("hooks")),
      entry("groupCustomise", t("permissions"), page("permissions")),
      entry("groupCustomise", t("agents"), page("agents")),
      entry("groupCustomise", t("skills"), page("skills")),
      entry("groupCustomise", t("memory"), page("memory")),
      entry("groupCustomise", t("instructions"), page("instructions")),
      entry("groupCustomise", t("plugins"), page("plugins")),
      entry("groupCustomise", t("chrome"), page("chrome")),
      entry("groupCustomise", t("desktop"), setDesktop, {
        checked: props.session.desktop,
        note: t("desktopNote"),
      }),
      entry("groupCustomise", t("sandbox"), page("sandbox")),
      entry("groupSettings", t("settings"), page("settings")),
      entry("groupSettings", t("status"), page("status")),
      entry("groupSettings", t("remote"), () => toggleRemote(id), {
        checked: !!props.session.remote,
        note: t("remoteNote"),
      }),
      entry("groupSettings", t("terminal"), () => void openTerminal(id, false), {
        note: t("terminalNote"),
      }),
      entry("groupSettings", t("signIn"), () => void openTerminal(id, true)),
    ];
  };

  // ----- the list above the box: the / menu or files to mention -----

  const typedCommand = () =>
    menu() === null && !hidden() ? /^\/(\S*)$/.exec(text())?.[1] : undefined;
  const search = () => menu() ?? typedCommand();
  createEffect(on(search, (search) => search !== undefined && !details() && void learn()));

  const mention = createMemo(() => {
    if (hidden() || menu() !== null) return undefined;
    return /(?:^|\s)@([^\s@"]*)$/.exec(text().slice(0, caret()))?.[1];
  });
  let asking = 0;
  createEffect(
    on(mention, (wanted) => {
      const mine = ++asking;
      if (wanted === undefined) return setFound([]);
      setTimeout(async () => {
        if (mine !== asking) return;
        const list = await attempt<string[]>({ call: "findFiles", project: props.session.project, text: wanted });
        if (mine === asking) setFound(list ?? []);
      }, 100);
    }),
  );

  const entries = createMemo((): Entry[] => {
    const wanted = search()?.toLowerCase();
    if (wanted !== undefined) {
      const commands = (details()?.commands ?? [])
        .filter((command) => !(command.name in OWN_COMMANDS))
        .map((command) => ({
          group: t("groupCommands"),
          label: `/${command.name}`,
          note: plain(command.description),
          code: true,
          run: () => compose(`/${command.name} `),
        }));
      const prompts = state.prompts
        .filter(({ project }) => !project || project === props.session.project)
        .map(({ name, text }) => ({
          group: t("prompts"),
          label: name,
          note: text.split("\n")[0]?.slice(0, 100),
          run: () => compose(text),
        }));
      const manage = {
        group: t("prompts"),
        label: t("managePrompts"),
        run: () => setDialog({ kind: "prompts", project: props.session.project }),
      };
      const all = [...actions(), ...prompts, manage, ...commands];
      if (!wanted) return all;
      const rank = (entry: Entry) => {
        const label = entry.label.toLowerCase().replace(/^\//, "");
        return label.startsWith(wanted) ? 0 : label.includes(wanted) ? 1 : 2;
      };
      return all.filter((entry) => rank(entry) < 2).toSorted((a, b) => rank(a) - rank(b));
    }
    const name = mention();
    if (name === undefined) return [];
    const replace = (added: string) => () => insert(added, caret() - name.length - 1);
    const agents = (details()?.agents ?? [])
      .filter((agent) => name && agent.name.toLowerCase().includes(name.toLowerCase()))
      .slice(0, 5)
      .map((agent) => ({
        group: t("agents"),
        label: agent.name,
        note: plain(agent.description),
        run: replace(`@agent-${agent.name} `),
      }));
    // The last answer can be for fewer letters, and Enter must not choose a file that no longer fits.
    const part = name.toLowerCase().replaceAll("\\", "/");
    const fitting = found().filter((path) => path.toLowerCase().includes(part));
    const paths = fitting.map((path) => ({
      group: t("files"),
      label: baseName(path) + (path.endsWith("/") ? "/" : ""),
      note: path,
      code: true,
      // After a folder, the search goes on inside it.
      run: replace(path.endsWith("/") ? `@${path}` : `${quoted(path)} `),
    }));
    return [...paths, ...agents];
  });
  createEffect(on([search, mention], () => setChosen(0)));
  const isOpen = () => menu() !== null || entries().length > 0;

  const close = () => {
    setMenu(null);
    setHidden(true);
  };
  const accept = (entry: Entry | undefined) => {
    if (!entry || entry.disabled) return;
    const command = typedCommand() !== undefined;
    close();
    // The typed search is not part of the message.
    if (command) edit("");
    box.focus();
    entry.run();
  };
  // A click anywhere else closes the menu.
  onMount(() => {
    const outside = (event: PointerEvent) => {
      if (isOpen() && !(event.target as HTMLElement).closest(`[data-box="${id}"]`)) close();
    };
    addEventListener("pointerdown", outside);
    onCleanup(() => removeEventListener("pointerdown", outside));
  });

  /** Returns true if the key belonged to the open list. */
  const listKey = (event: KeyboardEvent) => {
    const all = entries();
    if (!isOpen()) return false;
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (step && all.length) {
      setChosen((chosen() + step + all.length) % all.length);
      list?.querySelector(`[data-index="${chosen()}"]`)?.scrollIntoView({ block: "nearest" });
    } else if (event.key === "Escape") {
      close();
      box.focus();
    } else if ((event.key === "Enter" && !event.shiftKey) || event.key === "Tab") {
      // A command that is written out in full is sent.
      if (event.key === "Enter" && all[chosen()]?.label === text()) return false;
      if (!all.length) return false;
      accept(all[chosen()]);
    } else return false;
    event.preventDefault();
    event.stopPropagation();
    return true;
  };
  // The sub-agents of this conversation, and the commands that run in the background.
  const agents = createMemo(() => agentsIn(conversations[id]?.items));
  const activeAgents = () =>
    Math.max(props.session.tasks.length, agents().filter((agent) => agent.state === "working").length);
  const agentDot = () => (activeAgents() > 0 ? "active" : agents().at(-1)?.state === "failed" ? "failed" : "");
  /** What Claude suggests saying next, shown dim in the empty box. */
  const ghost = () =>
    !text() && !busy() && !dictation() && menu() === null && !hidden() ? props.session.suggestion ?? undefined : undefined;
  const key = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    const suggested = ghost();
    if (event.key === "Tab" && !event.shiftKey && !event.ctrlKey && !event.altKey && suggested) {
      event.preventDefault();
      return compose(suggested);
    }
    if (listKey(event) || dictationKey(event)) return;
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      event.stopPropagation();
      const [queued] = props.session.waiting;
      const empty = !text().trim() && !images().length && !files().length;
      void (empty && queued ? sendNow(queued.id) : send());
    } else if (event.key === "ArrowUp" && !event.shiftKey && !box.selectionEnd && props.session.waiting.length) {
      event.preventDefault();
      void takeBack(props.session.waiting.map((message) => message.id), true);
    } else if (event.key === "ArrowUp" && !text()) {
      const items = conversations[id]?.items ?? [];
      const last = items.findLast((item) => item.body.kind === "user")?.body;
      if (last?.kind === "user") {
        event.preventDefault();
        edit(last.text);
      }
    }
  };

  // Dropped files and returned messages arrive as events on the pane.
  onMount(() => {
    const pane = box.closest("[data-pane]");
    const dropped = (event: Event) => attach((event as CustomEvent<string[]>).detail);
    const returned = (event: Event) => compose((event as CustomEvent<string>).detail);
    const added = (event: Event) => {
      const before = text().trimEnd();
      compose(`${before}${before ? "\n" : ""}${(event as CustomEvent<string>).detail}`);
    };
    pane?.addEventListener("files", dropped);
    pane?.addEventListener("dictate", toggleDictation);
    pane?.addEventListener("compose", returned);
    pane?.addEventListener("insert", added);
    onCleanup(() => {
      pane?.removeEventListener("files", dropped);
      pane?.removeEventListener("dictate", toggleDictation);
      pane?.removeEventListener("compose", returned);
      pane?.removeEventListener("insert", added);
    });
  });

  /** `claude-sonnet-5-5` reads as "Sonnet 5.5". A name of another shape is shown as it is. */
  const version = (full: string) => {
    const known = /^claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?(\[1m\])?$/.exec(full);
    // The CLI also accepts a family alone, such as "sonnet".
    if (/^[a-z]+$/.test(full)) return full.charAt(0).toUpperCase() + full.slice(1);
    if (!known) return full || undefined;
    const [, family = "", major = "", minor, long] = known;
    const name = family.charAt(0).toUpperCase() + family.slice(1);
    return `${name} ${minor ? `${major}.${minor}` : major}${long ? " (1M)" : ""}`;
  };
  const modelItems = (): MenuItem[] => {
    const known = details();
    if (!known) return [];
    const levels = model()?.efforts ?? [];
    const fixed = model() && !model()?.thinkingOff;
    const problem = fastProblem();
    return [
      { heading: true, label: t("model") },
      ...modelsOf(known).map((option) => ({
        label: option.name || option.value,
        // Most names say the version. The ones that do not get it underneath.
        note: /\d/.test(option.name) ? undefined : version(option.resolved),
        checked: option === model(),
        run: () => void attempt({ call: "setModel", session: id, model: option.value }),
      })),
      ...(levels.length ? [{ heading: true, label: t("effort") } as MenuItem] : []),
      ...levels.map((level) => ({
        label: effortName(level),
        checked: props.session.effort === level,
        run: () => void attempt({ call: "setEffort", session: id, effort: level }),
      })),
      { heading: true, label: t("more") },
      {
        label: t("thinkingSwitch"),
        note: fixed ? t("thinkingFixed") : undefined,
        checked: props.session.thinking,
        disabled: fixed && props.session.thinking,
        run: setThinking,
      },
      {
        label: t("fastMode"),
        note: problem,
        checked: props.session.fast,
        disabled: !!problem,
        run: setFast,
      },
    ];
  };
  // The clock ticks once a second, so it can be a little behind.
  const cacheMinutes = () =>
    Math.ceil(((props.session.cacheUntil ?? 0) - clock() - 1500) / 60000);

  return (
    <div class="composer" data-box={id}>
      <Show when={working()}>
        <div class="activity" role="status">
          <span class="dot active" />
          <Show
            when={props.session.phase === "needsYou"}
            fallback={
              <span class="target" dir="auto">
                {props.session.activity ?? t(props.session.phase as Key)}
              </span>
            }
          >
            <button type="button" class="link" onClick={() => focusApproval(props.session.approvals[0]?.request)}>
              {t("waitingForYou")}
            </button>
          </Show>
          <span class="faint">{elapsed(clock() - props.session.since)}</span>
        </div>
      </Show>
      <For each={props.session.waiting}>
        {(message) => (
          <div class="waiting">
            <span class="target" dir="auto">
              {message.text || t("images", { n: message.images })}
            </span>
            <span class="queued-tag">{t("queued")}</span>
            <span class="queued-actions">
              <IconButton icon="trash" label={t("removeWaiting")} onClick={() => void takeBack([message.id], false)} />
              <IconButton icon="edit" label={t("editWaiting")} onClick={() => void takeBack([message.id], true)} />
              <IconButton icon="send" label={t("sendNow")} onClick={() => void sendNow(message.id)} />
            </span>
          </div>
        )}
      </For>
      <div class="message-box">
        <Show when={isOpen()}>
          <div class="suggestions">
            <Show when={menu() !== null}>
              <input
                type="text"
                dir="auto"
                placeholder={t("searchActions")}
                aria-label={t("searchActions")}
                ref={(input) => queueMicrotask(() => input.focus())}
                onInput={(event) => setMenu(event.currentTarget.value)}
                onKeyDown={listKey}
              />
            </Show>
            <div ref={(element) => (list = element)} class="suggestion-list" role="listbox">
              <For each={entries()} fallback={<p class="empty">{t(details() ? "noResults" : "loading")}</p>}>
                {(entry, index) => (
                  <>
                    <Show when={!search() && entry.group !== entries()[index() - 1]?.group}>
                      <div class="group">{entry.group}</div>
                    </Show>
                    <button
                      type="button"
                      role="option"
                      tabindex="-1"
                      data-index={index()}
                      aria-selected={index() === chosen()}
                      aria-checked={entry.checked}
                      disabled={entry.disabled}
                      title={entry.note}
                      onPointerMove={() => setChosen(index())}
                      onClick={() => accept(entry)}
                    >
                      <span class="entry" dir={entry.code ? "ltr" : "auto"}>
                        {entry.label}
                      </span>
                      <span class="faint" dir={entry.code && mention() !== undefined ? "ltr" : "auto"}>
                        {entry.note}
                      </span>
                      <Show when={entry.checked !== undefined}>
                        <span class="switch" classList={{ on: entry.checked }} />
                      </Show>
                    </button>
                  </>
                )}
              </For>
            </div>
          </div>
        </Show>
        <Show when={images().length || files().length}>
          <div class="chips">
            <For each={images()}>
              {(image) => (
                <span class="chip">
                  <img src={`data:${image.mediaType};base64,${image.data}`} alt="" />
                  <IconButton
                    icon="close"
                    label={t("removeImage")}
                    onClick={() => setImages((list) => list.filter((other) => other !== image))}
                  />
                </span>
              )}
            </For>
            <For each={files()}>
              {(path) => (
                <span class="chip" title={path}>
                  <FileIcon path={path} />
                  <span class="target" dir="ltr">
                    {baseName(path)}
                  </span>
                  <IconButton
                    icon="close"
                    label={t("removeFile", { name: baseName(path) })}
                    onClick={() => setFiles((list) => list.filter((other) => other !== path))}
                  />
                </span>
              )}
            </For>
          </div>
        </Show>
        <Show when={speechOff() === id}>
          <div class="speech-off" role="alert">
            <span>{t("speechOff")}</span>
            <button type="button" class="link" onClick={() => void speechSettings()}>
              {t("speechSettings")}
            </button>
            <button
              type="button"
              class="link"
              onClick={() => {
                setSpeechOff(null);
                box.focus();
                void voiceTyping();
              }}
            >
              {t("speechPanel")}
            </button>
            <IconButton icon="close" label={t("speechClose")} onClick={() => setSpeechOff(null)} />
          </div>
        </Show>
        <Show when={dictation()}>
          {(stage) => (
            <div class={`dictation ${stage()}`} role="status">
              <span class="dot active" />
              {t(DICTATION[stage()])}
            </div>
          )}
        </Show>
        <textarea
          ref={box}
          class="typed"
          rows="1"
          placeholder={ghost() ?? t(props.session.waiting.length ? "queueKeys" : busy() ? "messageQueue" : "message")}
          classList={{ suggested: !!ghost() }}
          aria-label={t("message")}
          aria-description={ghost() ? t("suggestionTip") : undefined}
          value={text()}
          onInput={(event) => {
            // Typing takes over. What has been written stays.
            if (dictation()) cancelDictation();
            edit(event.currentTarget.value, event.currentTarget.selectionStart);
          }}
          onKeyDown={key}
          onKeyUp={released}
          onClick={moved}
          onPaste={(event) => void paste(event)}
        />
        <Show when={ghost()}>
          <kbd class="tab-hint" title={t("suggestionTip")}>
            Tab
          </kbd>
        </Show>
        <div class="box-bar">
          <Menu
            label={t("add")}
            items={() => [
              { label: t("attachFile"), note: t("attachFileNote"), run: () => void pickFiles() },
              { label: t("mentionFile"), note: t("mentionFileNote"), run: mentionFile },
              { label: t("browse"), note: t("browseNote"), run: browse },
            ]}
          >
            <Icon name="plus" />
          </Menu>
          <IconButton
            icon="slash"
            label={t("commands")}
            pressed={menu() !== null}
            onClick={() => (menu() === null ? setMenu("") : close())}
          />
          <Show when={props.session.context !== null}>
            <button
              type="button"
              class="icon-button context"
              title={t("contextTip", { n: props.session.context ?? 0 })}
              aria-label={t("contextTip", { n: props.session.context ?? 0 })}
              onClick={page("context")}
            >
              <Ring percent={props.session.context ?? 0} />
            </button>
          </Show>
          <Show when={props.session.tasks.length || agents().length}>
            <button
              type="button"
              class="pick tasks"
              title={t("tasksTip")}
              onClick={() => setDialog({ kind: "tasks", session: id })}
            >
              <span class={`dot ${agentDot()}`} />
              <span class="pick-name">{t("tasks")}</span>
              <Show when={activeAgents() > 0}>
                <span class="count">{activeAgents()}</span>
              </Show>
            </button>
          </Show>
          <Menu
            class="pick model"
            label={t("modelAndEffort")}
            button={(element) => (modelButton = element)}
            onOpen={() => void learn()}
            items={modelItems}
          >
            <span class="pick-name" dir="ltr">{modelName()}</span>
            <Show when={props.session.effort}>
              {(effort) => <span class="effort">{effortName(effort())}</span>}
            </Show>
            <Show when={props.session.fast}>
              <Icon name="fast" />
            </Show>
          </Menu>
          <Show when={props.session.remote}>
            {(address) => (
              <button
                type="button"
                class="icon-button remote-on"
                title={t("remoteActive")}
                aria-label={t("remoteActive")}
                onClick={() => openLink(address())}
              >
                <Icon name="mobile" />
              </button>
            )}
          </Show>
          <span class="space" />
          <Show when={cacheMinutes() > 0}>
            <span class="cache" title={t("cacheTip", { n: cacheMinutes() })}>
              <Icon name="history" />
              {t("minutes", { n: cacheMinutes() })}
            </span>
          </Show>
          <button
            type="button"
            class="icon-button microphone"
            classList={{ recording: !!dictation() }}
            title={`${t(dictation() ? "dictateStop" : "dictate")}${hint("dictate")}`}
            aria-label={t(dictation() ? "dictateStop" : "dictate")}
            aria-pressed={!!dictation()}
            onPointerDown={pressMicrophone}
            onClick={clickMicrophone}
          >
            <Icon name="microphone" />
          </button>
          <IconButton
            icon="waves"
            label={t(voiceOn() ? "voiceOff" : "voiceOn")}
            pressed={voiceOn()}
            class={speaking() && voiceOn() ? "voice speaking" : "voice"}
            onClick={toggleVoice}
          />
          <Menu
            class={`pick mode ${profile()}`}
            label={t("profile")}
            items={() =>
              PROFILES.map((name) => ({
                label: t(name),
                note: t(`${name}Note`),
                checked: profile() === name,
                danger: name === "full",
                run: () => setProfile(props.session.project, name),
              }))
            }
          >
            <span class="pick-name">{t(profile())}</span>
          </Menu>
          <Show when={busy()}>
            <IconButton icon="stop" label={`${t("stop")} (Esc)`} class="stop" onClick={interrupt} />
          </Show>
          <Show when={!busy() || text().trim() || images().length || files().length}>
            <IconButton
              icon="send"
              label={`${t(busy() ? "queue" : "send")} (Enter)`}
              class="send"
              onClick={() => void send()}
            />
          </Show>
        </div>
      </div>
    </div>
  );
}
