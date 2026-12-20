// The keyboard inside an editor. Apart from keys.ts, which must not pull the editor into start-up.
import { Prec } from "@codemirror/state";
import { EditorView } from "@codemirror/view";

import { type CommandId, type Run, chordOf, commandsFor, isLetter, known, setActive } from "./keys";

/** Gives an editor commands, under the keys that are set at the time of each key press. */
export const editorKeys = (commands: Partial<Record<CommandId, Run>>) => [
  EditorView.updateListener.of((update) => {
    if (update.focusChanged && update.view.hasFocus) setActive(update.view);
  }),
  EditorView.domEventObservers({
    focus: (_event, view) => void known.set(view, { ...known.get(view), ...commands }),
  }),
  Prec.highest(
    EditorView.domEventHandlers({
      keydown: (event, view) => {
        if (isLetter(event)) return false;
        const id = commandsFor(chordOf(event)).find((id) => commands[id as CommandId]);
        const run = commands[id as CommandId];
        if (!run) return false;
        run(view);
        event.stopPropagation();
        return true;
      },
    }),
  ),
];
