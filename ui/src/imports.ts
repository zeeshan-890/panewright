// Reads VS Code colour themes and snippet files. They come from strangers, so only plain colours
// and texts of limited size are taken from them.

/** Largest file that is read. */
export const MAX_IMPORT = 1024 * 1024;
const MAX_SNIPPETS = 500;
const MAX_BODY = 4000;

export type ImportedTheme = { name: string; dark: boolean; colors: Record<string, string> };
export type Snippet = { prefix: string; body: string; description: string; languages: string[] };

/** JSON with comments and trailing commas, which is what VS Code writes. */
export function parseJsonc(text: string): unknown {
  // Strings are matched first, so that "//" inside one is left alone.
  const parts = /("(?:\\.|[^"\\])*")|\/\/[^\n]*|\/\*[\s\S]*?\*\//g;
  const bare = text.replace(/^\uFEFF/, "").replace(parts, (_, string: string | undefined) => string ?? " ");
  return JSON.parse(bare.replace(/("(?:\\.|[^"\\])*")|,(?=\s*[}\]])/g, (_, string: string | undefined) => string ?? ""));
}

const record = (value: unknown): Record<string, unknown> =>
  value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : {};

const colour = (value: unknown) =>
  typeof value === "string" && /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(value) ? value : undefined;

// Each of our colours, and VS Code's names for it, the best first.
const COLOURS: Record<string, string[]> = {
  "--editor": ["editor.background"],
  "--side": ["sideBar.background", "editorGroupHeader.tabsBackground"],
  "--raised": ["input.background", "dropdown.background"],
  "--popup": ["editorWidget.background", "menu.background"],
  "--line": ["sideBar.border", "panel.border", "editorGroup.border"],
  "--edge": ["input.border", "widget.border", "dropdown.border"],
  "--text": ["foreground", "editor.foreground"],
  "--strong": ["editor.foreground", "foreground"],
  "--faint": ["descriptionForeground", "tab.inactiveForeground"],
  "--hover": ["list.hoverBackground"],
  "--selected": ["list.activeSelectionBackground", "list.inactiveSelectionBackground"],
  "--accent": ["button.background", "focusBorder"],
  "--accent-hover": ["button.hoverBackground"],
  "--link": ["textLink.foreground"],
  "--code": ["textCodeBlock.background"],
  "--good": ["gitDecoration.addedResourceForeground", "terminal.ansiGreen"],
  "--warn": ["editorWarning.foreground", "terminal.ansiYellow"],
  "--bad": ["errorForeground", "editorError.foreground"],
  "--added": ["diffEditor.insertedTextBackground"],
  "--removed": ["diffEditor.removedTextBackground"],
};

// Each colour of code, and the TextMate scope that usually carries it.
const TOKENS: Record<string, string> = {
  "--tok-keyword": "keyword",
  "--tok-control": "keyword.control",
  "--tok-string": "string",
  "--tok-regexp": "string.regexp",
  "--tok-escape": "constant.character.escape",
  "--tok-number": "constant.numeric",
  "--tok-comment": "comment",
  "--tok-type": "entity.name.type",
  "--tok-call": "entity.name.function",
  "--tok-name": "variable",
  "--tok-constant": "variable.other.constant",
  "--tok-tag": "entity.name.tag",
  "--tok-attribute": "entity.other.attribute-name",
};

/** The colour of the rule whose scope fits `wanted` most closely. Later rules win a tie. */
function scoped(rules: unknown[], wanted: string): string | undefined {
  let best: string | undefined;
  let length = 0;
  for (const rule of rules) {
    const { scope, settings } = record(rule);
    const found = colour(record(settings).foreground);
    if (!found) continue;
    const scopes = typeof scope === "string" ? scope.split(",") : Array.isArray(scope) ? scope : [];
    for (const one of scopes) {
      if (typeof one !== "string") continue;
      const name = one.trim();
      if ((name === wanted || wanted.startsWith(`${name}.`)) && name.length >= length) {
        best = found;
        length = name.length;
      }
    }
  }
  return best;
}

/** Throws if the text is not a theme. A theme that builds on another one gives only its own. */
export function readTheme(text: string, fallbackName: string): ImportedTheme {
  const theme = record(parseJsonc(text));
  const given = record(theme.colors);
  const rules = Array.isArray(theme.tokenColors) ? theme.tokenColors : [];
  const colors: Record<string, string> = {};
  for (const [ours, theirs] of Object.entries(COLOURS)) {
    const found = theirs.map((name) => colour(given[name])).find(Boolean);
    if (found) colors[ours] = found;
  }
  for (const [ours, scope] of Object.entries(TOKENS)) {
    const found = scoped(rules, scope);
    if (found) colors[ours] = found;
  }
  if (!Object.keys(colors).length) throw new Error("no colours");
  const background = colors["--editor"]?.slice(1) ?? "";
  // Without a stated type, the brightness of the background tells.
  const bright =
    background.length >= 6 &&
    [0, 2, 4].reduce((sum, at) => sum + parseInt(background.slice(at, at + 2), 16), 0) > 384;
  const dark = typeof theme.type === "string" ? !/light/i.test(theme.type) : !bright;
  const name = typeof theme.name === "string" && theme.name.trim() ? theme.name : fallbackName;
  return { name: name.slice(0, 80), dark, colors };
}

const texts = (value: unknown): string[] =>
  (Array.isArray(value) ? value : [value]).filter((one): one is string => typeof one === "string");

/**
 * The snippets of a `.code-snippets` file, or of a language's file such as `python.json`, whose
 * name then says the language. Without a language a snippet is offered everywhere.
 */
export function readSnippets(text: string, fileName: string): Snippet[] {
  const language = /^(.+)\.json$/i.exec(fileName)?.[1]?.toLowerCase();
  const found: Snippet[] = [];
  for (const value of Object.values(record(parseJsonc(text)))) {
    const { prefix, body, description, scope } = record(value);
    const content = texts(body).join("\n");
    if (!content || content.length > MAX_BODY) continue;
    const languages =
      typeof scope === "string"
        ? scope.split(",").map((one) => one.trim()).filter(Boolean)
        : language
          ? [language]
          : [];
    for (const one of texts(prefix)) {
      if (found.length >= MAX_SNIPPETS) return found;
      if (!one || one.length > 100) continue;
      const note = texts(description).join(" ").slice(0, 200);
      found.push({ prefix: one, body: content, description: note, languages });
    }
  }
  return found;
}
