// Terminal output on its way from the host to the terminals on screen.
import type { Shell } from "./generated/Shell";
import { attempt, call } from "./store";

export type Piece = { reset: boolean; old: boolean; end: number; bytes: Uint8Array };
type Screen = (piece: Piece) => void;

const screens = new Map<number, Screen[]>();

function tellHost(fresh: number[]) {
  // Fails only when the host is gone. `reconnected` repeats it then.
  call({ call: "viewTerminals", terminals: [...screens.keys()], fresh }).catch(() => {});
}

/** Receives everything a terminal draws, from the start of what is kept. Returns how to stop. */
export function watchTerminal(id: number, screen: Screen): () => void {
  screens.set(id, [...(screens.get(id) ?? []), screen]);
  tellHost([id]);
  return () => {
    const rest = (screens.get(id) ?? []).filter((other) => other !== screen);
    if (rest.length) screens.set(id, rest);
    else screens.delete(id);
    tellHost([]);
  };
}

/** Whether this screen answers questions from programs. Only one of several may. */
export const answers = (id: number, screen: Screen) => screens.get(id)?.[0] === screen;

export const reconnected = () => screens.size && tellHost([...screens.keys()]);

/** `[u32 terminal][u32 flags][u64 end][bytes]`, see `terminal_output` in kk-ipc. */
export function draw(message: ArrayBuffer | number[]) {
  const buffer = message instanceof ArrayBuffer ? message : new Uint8Array(message).buffer;
  const header = new DataView(buffer);
  const id = header.getUint32(0, true);
  const flags = header.getUint32(4, true);
  const piece = {
    reset: (flags & 1) !== 0,
    old: (flags & 2) !== 0,
    end: Number(header.getBigUint64(8, true)),
    bytes: new Uint8Array(buffer, 16),
  };
  for (const screen of screens.get(id) ?? []) screen(piece);
}

// ----- shells -----

let shells: Promise<Shell[] | undefined> | undefined;
/** The shells on this PC. Asked for once, unless it failed. */
export async function listShells(): Promise<Shell[]> {
  shells ??= attempt<Shell[]>({ call: "shells" });
  const list = await shells;
  if (!list) shells = undefined;
  return list ?? [];
}

/** The shell that was chosen last, or null for the host's choice. */
export const defaultShell = () => localStorage.getItem("shell");
export const rememberShell = (id: string) => localStorage.setItem("shell", id);

export const openShell = (
  project: string,
  shell: string | null,
  folder: string | null = null,
  size = { columns: 100, rows: 30 },
) => attempt<number>({ call: "openTerminal", project, shell, folder, ...size });
