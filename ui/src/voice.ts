// Talking with Claude: Windows writes down what is said, and a Windows voice reads answers aloud.
import { Channel, invoke } from "@tauri-apps/api/core";
import { createSignal } from "solid-js";

import { voiceCommands } from "./commands";
import type { Dictated } from "./generated/Dictated";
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

/** Forgets the current dictation. Nothing more is written after this. */
function forget() {
  round++;
  clearTimeout(finishing);
  setDictating(null);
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
