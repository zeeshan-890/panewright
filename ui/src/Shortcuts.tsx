// Choosing keyboard shortcuts.
import { For, Show, createMemo, createSignal } from "solid-js";

import { labelOf } from "./commands";
import {
  COMMANDS,
  SHORTCUTS,
  chordOf,
  chosenKeys,
  conflictsOf,
  isLetter,
  isTaken,
  keysOf,
  scopeOf,
  setChosenKeys,
  usualKeys,
} from "./keys";
import { IconButton, Modal } from "./parts";
import { saveLayout } from "./store";
import { t } from "./text";

/** Sets the keys of a command. `null` goes back to the usual ones. */
function setKeys(id: string, keys: string | null) {
  const { [id]: _, ...rest } = chosenKeys();
  setChosenKeys(keys === null || keys === usualKeys(id) ? rest : { ...rest, [id]: keys });
  saveLayout();
}

function Row(props: { id: string }) {
  const [listening, setListening] = createSignal(false);
  const [problem, setProblem] = createSignal("");
  const conflicts = () => conflictsOf(props.id).map(labelOf);
  const press = (event: KeyboardEvent) => {
    if (!listening()) return;
    event.preventDefault();
    event.stopPropagation();
    const chord = chordOf(event);
    if (!chord) return; // Ctrl and such alone; the key itself follows
    if (chord === "Escape") return setListening(false);
    if (isLetter(event) || isTaken(chord)) return setProblem(t("keysTaken", { keys: chord }));
    setProblem("");
    setListening(false);
    setKeys(props.id, chord);
  };
  return (
    <div class="fact shortcut">
      <span class="fact-label">{labelOf(props.id)}</span>
      <Show when={scopeOf(props.id) !== "window"}>
        <span class="faint">{t(scopeOf(props.id) === "editor" ? "editor" : "debug")}</span>
      </Show>
      <button
        type="button"
        class="keys"
        classList={{ listening: listening(), changed: props.id in chosenKeys() }}
        title={t("changeKeys")}
        onClick={() => (setProblem(""), setListening(true))}
        onKeyDown={press}
        onBlur={() => setListening(false)}
      >
        {listening() ? t("pressKeys") : keysOf(props.id) || "—"}
      </button>
      <IconButton
        icon="undo"
        label={`${t("usualKeys")}: ${usualKeys(props.id) || "—"}`}
        disabled={!(props.id in chosenKeys())}
        onClick={() => setKeys(props.id, null)}
      />
      <IconButton
        icon="close"
        label={t("noKeys")}
        disabled={!keysOf(props.id)}
        onClick={() => setKeys(props.id, "")}
      />
      <Show when={problem() || conflicts().length}>
        <span class="fact-note warn">
          {problem() || t("keysConflict", { others: conflicts().join(", ") })}
        </span>
      </Show>
    </div>
  );
}

export function ShortcutsDialog(props: { onDone: () => void }) {
  const [search, setSearch] = createSignal("");
  const shown = createMemo(() => {
    const words = search().toLowerCase().split(/\s+/).filter(Boolean);
    const fits = (id: string) => `${labelOf(id)} ${keysOf(id)}`.toLowerCase();
    return COMMANDS.filter((id) => words.every((word) => fits(id).includes(word)));
  });
  return (
    <Modal label={t("shortcuts")} class="page" onClose={props.onDone}>
      <header>
        <h2>{t("shortcuts")}</h2>
        <span class="space" />
        <input
          type="text"
          autofocus
          placeholder={t("search")}
          aria-label={t("search")}
          onInput={(event) => setSearch(event.currentTarget.value)}
        />
      </header>
      <div class="page-body">
        <p class="faint">{t("shortcutsNote")}</p>
        <For each={shown()} fallback={<p class="empty">{t("noResults")}</p>}>
          {(id) => <Row id={id} />}
        </For>
      </div>
      <footer class="buttons">
        <button
          type="button"
          disabled={!Object.keys(chosenKeys()).some((id) => id in SHORTCUTS)}
          onClick={() => (setChosenKeys({}), saveLayout())}
        >
          {t("allUsualKeys")}
        </button>
        <button type="button" onClick={props.onDone}>
          {t("close")}
        </button>
      </footer>
    </Modal>
  );
}
