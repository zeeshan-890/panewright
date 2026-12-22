// Talking with Claude: speech is written down by the model on this PC, or by Windows without it,
// and a Windows voice reads answers aloud.
import { Channel, invoke } from "@tauri-apps/api/core";
import { createSignal } from "solid-js";

import { voiceCommands } from "./commands";
import type { Dictated } from "./generated/Dictated";
import { type Recorder, record } from "./recorder";
import { toast } from "./store";
import { t } from "./text";

/** The session that answers aloud. Only one can, because there is one microphone. */
export const [talking, setTalking] = createSignal<string | null>(null);
export const [speaking, setSpeaking] = createSignal(false);

/** Longest part of an answer that is read. The rest is on the screen. */
const MAX_SPOKEN = 900;

// ----- dictation -----

/** `starting` until the microphone is open, `finishing` while Windows writes the last words. */
export type Stage = "starting" | "listening" | "finishing";
export const [dictating, setDictating] = createSignal<{ session: string; stage: Stage } | null>(null);
/** The session whose message box explains that Windows does not allow dictation. */
export const [speechOff, setSpeechOff] = createSignal<string | null>(null);

/** How long the last words may take after stopping. */
const FINISH_LIMIT = 12_000;
/** Numbers the dictations, so that a late word of an old one is ignored. */
let round = 0;
let finishing: ReturnType<typeof setTimeout> | undefined;

/** The microphone, while the model on this PC is writing down. */
let recorder: Recorder | null = null;
/** Phrases that are being written down, one after another. */
let writing: Promise<void> = Promise.resolve();

/** Dictation stops after this long without a word, or after five minutes in all. */
const SILENT_LIMIT = 30_000;
const TOTAL_LIMIT = 5 * 60_000;
let total: ReturnType<typeof setTimeout> | undefined;

/** Forgets the current dictation. Nothing more is written after this. */
function forget() {
  round++;
  clearTimeout(total);
  recorder?.stop(false);
  recorder = null;
  void invoke("local_speech_end").catch(() => {});
  clearTimeout(finishing);
  setDictating(null);
}

/** Records here and has the model on this PC write down each phrase while it is said. */
async function dictateHere(session: string, write: (words: string) => void) {
  const mine = round;
  let said = "";
  writing = Promise.resolve();
  /** Counts finished phrases, so a late guess of one is not written over its final words. */
  let finished = 0;
  let guessing = false;
  const hear = async (sound: Uint8Array) => {
    if (mine !== round) return null;
    try {
      return await invoke<string>("transcribe", sound);
    } catch (error) {
      if (mine === round) {
        forget();
        toast(`${t("voiceFailed")} ${String(error)}`, true);
      }
      return null;
    }
  };
  const phrase = (sound: Uint8Array, done: boolean) => {
    if (done) {
      finished++;
      writing = writing.then(async () => {
        const text = await hear(sound);
        if (mine !== round || !text) return;
        said = [said, text].filter(Boolean).join(" ");
        write(said);
      });
    } else if (!guessing) {
      // One guess at a time. The next one has more of the sentence anyway.
      guessing = true;
      const during = finished;
      writing = writing.then(async () => {
        const text = during === finished ? await hear(sound) : null;
        guessing = false;
        if (mine === round && during === finished && text) write([said, text].filter(Boolean).join(" "));
      });
    }
  };
  try {
    const opened = await record(
      phrase,
      () => {
        if (mine !== round) return;
        toast(t("dictation_silence"));
        stopDictation();
      },
      SILENT_LIMIT,
    );
    if (mine !== round) return opened.stop(false);
    recorder = opened;
    total = setTimeout(stopDictation, TOTAL_LIMIT);
    setDictating({ session, stage: "listening" });
  } catch (error) {
    if (mine !== round) return;
    forget();
    toast(`${t("voiceFailed")} ${String(error)}`, true);
  }
}

/** Writes what is said into `write`, which gets everything said so far each time. */
export async function startDictation(session: string, write: (words: string) => void) {
  forget();
  hush();
  setSpeechOff(null);
  const mine = round;
  let said = "";
  const channel = new Channel<Dictated>();
  channel.onmessage = (report) => {
    if (mine !== round) return;
    const stage = dictating()?.stage;
    if (report.kind === "listening") {
      if (stage === "starting") setDictating({ session, stage: "listening" });
    } else if (report.kind === "guess") {
      write([said, report.text].filter(Boolean).join(" "));
    } else if (report.kind === "said") {
      said = [said, report.text].filter(Boolean).join(" ");
      write(said);
    } else {
      forget();
      if (report.why === "privacy") setSpeechOff(session);
      else if (report.why === "failed") toast(`${t("voiceFailed")} ${report.detail ?? ""}`, true);
      else if (report.why !== "stopped") toast(t(`dictation_${report.why}`), report.why !== "silence");
    }
  };
  setDictating({ session, stage: "starting" });
  if (await invoke<boolean>("local_speech").catch(() => false)) {
    if (mine === round) await dictateHere(session, write);
    return;
  }
  if (mine !== round) return;
  try {
    await invoke("dictate", { channel });
  } catch (error) {
    if (mine !== round) return;
    forget();
    toast(`${t("voiceFailed")} ${String(error)}`, true);
  }
}

const close = () =>
  invoke("dictate_stop").catch((error: unknown) => toast(`${t("voiceFailed")} ${String(error)}`, true));

/** Closes the microphone and keeps the words that are still coming. */
export function stopDictation() {
  const now = dictating();
  if (!now || now.stage === "finishing") return;
  setDictating({ ...now, stage: "finishing" });
  if (recorder) {
    const mine = round;
    clearTimeout(total);
    recorder.stop(true);
    recorder = null;
    // Each phrase has its own time limit, so this ends.
    void writing.then(() => mine === round && forget());
    return;
  }
  finishing = setTimeout(forget, FINISH_LIMIT);
  void close();
}

/** Closes the microphone and writes nothing more. */
export function cancelDictation() {
  if (!dictating()) return;
  forget();
  void close();
}

export const speechSettings = () =>
  invoke("speech_settings").catch((error: unknown) => toast(String(error), true));

/** Windows' own voice typing panel, for when dictation in the box is not allowed. */
export async function voiceTyping() {
  try {
    await invoke("voice_typing");
  } catch (error) {
    toast(`${t("voiceFailed")} ${String(error)}`, true);
  }
}

// Windows hands over the list a moment after it is first asked for.
export const [voices, setVoices] = createSignal(speechSynthesis.getVoices());
speechSynthesis.addEventListener("voiceschanged", () => setVoices(speechSynthesis.getVoices()));
export const voiceName = () => localStorage.getItem("voice") ?? "";
export const setVoiceName = (name: string) => localStorage.setItem("voice", name);

// ----- commands -----

export const [listening, setListening] = createSignal(false);

/** Listens for one of the known commands and does it. Speech is recognised by Windows, on this PC. */
export async function voiceCommand() {
  if (listening()) return;
  cancelDictation();
  hush();
  setListening(true);
  try {
    const commands = voiceCommands();
    const heard = await invoke<string | null>("listen", { phrases: [...commands.keys()] });
    const run = commands.get(heard?.toLowerCase() ?? "");
    if (!run) return toast(t("notUnderstood"));
    toast(`“${heard}”`);
    const answer = run();
    if (answer) speak(answer);
  } catch (error) {
    toast(`${t("voiceFailed")} ${String(error)}`, true);
  } finally {
    setListening(false);
  }
}

/** What is worth hearing: no code, no tables, no addresses. */
export function spoken(markdown: string): string {
  const text = markdown
    .replace(/```[\s\S]*?(```|$)/g, "\n")
    .replace(/^\s*\|.*$/gm, "")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/https?:\/\/\S+/g, "")
    .replace(/<[^>]+>/g, "")
    .replace(/^\s*(#+|[-*+]|>|\d+\.)\s+/gm, "")
    .replace(/[`*_~]/g, "")
    .replace(/\s*\n\s*/g, "\n")
    .trim();
  if (text.length <= MAX_SPOKEN) return text;
  const cut = text.slice(0, MAX_SPOKEN);
  const end = Math.max(...[". ", "? ", "! ", "۔", "\n"].map((mark) => cut.lastIndexOf(mark)));
  return cut.slice(0, end > 100 ? end + 1 : MAX_SPOKEN);
}

export function hush() {
  speechSynthesis.cancel();
  setSpeaking(false);
}

/** Reads a text aloud. `done` is called when it ends by itself. */
export function speak(markdown: string, done?: () => void) {
  hush();
  const text = spoken(markdown);
  if (!text) return done?.();
  const speech = new SpeechSynthesisUtterance(text);
  const language = /[\u0600-\u06ff]/.test(text) ? "ur" : "en";
  const fitting = voices().filter((voice) => voice.lang.startsWith(language));
  const voice = fitting.find((voice) => voice.name === voiceName()) ?? fitting[0];
  if (!voice && language !== "en") {
    toast(t("noVoice"), true);
    return done?.();
  }
  if (voice) speech.voice = voice;
  speech.onend = () => {
    setSpeaking(false);
    done?.();
  };
  speech.onerror = () => setSpeaking(false);
  setSpeaking(true);
  speechSynthesis.speak(speech);
}
