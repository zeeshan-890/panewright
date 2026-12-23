// The row above everything: the menus, the search for commands and the most used buttons.
import { For } from "solid-js";

import { nextWaiting } from "./actions";
import { canRun, runCommand } from "./commands";
import { treeProject } from "./files";
import { type CommandId, SHORTCUTS, canEdit, hint, keysOf, runInEditor, scopeOf } from "./keys";
import { IconButton, Menu, type MenuItem, Icon } from "./parts";
import {
  focused,
  pane,
  project,
  saveLayout,
  session,
  setDialog,
  setSidebar,
  setTheme,
  sidebar,
  theme,
  type Theme,
} from "./store";
import { type Key, THEME_NAMES, t } from "./text";

const line: MenuItem = { heading: true, label: "" };

/** A command as a line of a menu, with its keys. It is grey where it cannot work. */
function command(id: CommandId, label: Key = SHORTCUTS[id][0]): MenuItem {
  const editor = scopeOf(id) === "editor";
  return {
    label: t(label),
    note: keysOf(id),
    disabled: editor ? !canEdit(id) : !canRun(id),
    run: () => (editor ? runInEditor(id) : runCommand(id)),
  };
}

const look = (name: Theme, label: string): MenuItem => ({
  label,
  checked: theme() === name,
  run: () => {
    setTheme(name);
    saveLayout();
  },
});

const MENUS: [Key, () => MenuItem[]][] = [
  [
    "menuFile",
    () => [
      command("addProject", "openFolder"),
      command("openFile"),
      line,
      command("save"),
      command("closeFile"),
      line,
      command("newSession"),
      command("newTerminal"),
      line,
      { label: t("shortcuts"), run: () => setDialog({ kind: "shortcuts" }) },
    ],
  ],
  [
    "menuEdit",
    () => [
      command("find"),
      command("replace"),
      command("search"),
      line,
      command("format"),
      command("rename"),
      command("fix"),
      line,
      command("wrap"),
      command("mention"),
    ],
  ],
  [
    "menuView",
    () => [
      command("palette"),
      command("sidebar"),
      line,
      command("sessions"),
      command("files"),
      command("git"),
      command("problems"),
      command("debug"),
      line,
      command("split"),
      command("zoom"),
      command("focusView"),
      line,
      look("system", t("themeSystem")),
      ...(Object.entries(THEME_NAMES) as [Theme, Key][]).map(([name, key]) => look(name, t("themeNamed", { name: t(key) }))),
    ],
  ],
  [
    "menuGo",
    () => [
      command("back"),
      command("forward"),
      line,
      command("openFile"),
      command("goToLine"),
      command("definition"),
      command("references"),
      command("implementations"),
      line,
      command("nextFile"),
      command("previousFile"),
      command("nextChange"),
      command("previousChange"),
    ],
  ],
  [
    "menuSession",
    () => {
      const here = treeProject()?.id;
      const now = session(pane(focused())?.session);
      return [
        command("newSession"),
        {
          label: t("savedConversations"),
          disabled: !here || !project(here),
          run: () => here && setDialog({ kind: "saved", project: here }),
        },
        {
          label: t("rewind"),
          disabled: !now,
          run: () => now && setDialog({ kind: "rewindTo", session: now.id }),
        },
        command("stopSession"),
        line,
        { label: t("nextWaiting"), note: keysOf("next"), run: () => nextWaiting() },
        command("approvals"),
        line,
        command("prompts"),
        command("central"),
        command("broadcast"),
        command("actionLog"),
        line,
        command("dictate"),
        command("voice"),
      ];
    },
  ],
  [
    "menuRun",
    () => [
      command("startDebugging"),
      command("stopDebugging"),
      command("restartDebugging"),
      command("pause"),
      line,
      command("stepOver"),
      command("stepIn"),
      command("stepOut"),
      line,
      command("breakpoint"),
    ],
  ],
  ["menuTerminal", () => [command("newTerminal"), command("terminal")]],
];

export function MenuBar() {
  const toggle = () => {
    setSidebar(!sidebar());
    saveLayout();
  };
  return (
    <header class="menu-bar">
      <nav aria-label={t("menus")}>
        <For each={MENUS}>
          {([name, items]) => (
            <Menu class="menu-title" label={t(name)} items={items}>
              {t(name)}
            </Menu>
          )}
        </For>
      </nav>
      <button type="button" class="command-center" onClick={() => runCommand("palette")}>
        <Icon name="search" />
        <span>{t("searchCommands")}</span>
        <kbd>{keysOf("palette")}</kbd>
      </button>
      <div class="tools">
        <IconButton icon="newSession" label={`${t("newSession")}${hint("newSession")}`} onClick={() => runCommand("newSession")} />
        <IconButton icon="folderOpen" label={t("openFolder")} onClick={() => runCommand("addProject")} />
        <IconButton icon="save" label={`${t("save")}${hint("save")}`} onClick={() => runInEditor("save")} />
        <IconButton icon="terminal" label={`${t("toggleTerminal")}${hint("terminal")}`} onClick={() => runCommand("terminal")} />
        <IconButton icon="sidebar" label={`${t("toggleSidebar")}${hint("sidebar")}`} pressed={sidebar()} onClick={toggle} />
      </div>
    </header>
  );
}
