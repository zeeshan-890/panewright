// Icons by type for files and folders, drawn with the codicon font and a few short marks.
import "./fileIcons.css";

/** `[mark, colour]`. A mark of one to three capitals is drawn as letters, anything else is a codicon. */
type Look = readonly [string, string];

const SOURCE: Record<string, Look> = {
  ts: ["TS", "blue"], tsx: ["TS", "blue"], js: ["JS", "yellow"], jsx: ["JS", "yellow"],
  mjs: ["JS", "yellow"], cjs: ["JS", "yellow"], rs: ["RS", "orange"], py: ["PY", "blue"],
  java: ["JV", "red"], kt: ["KT", "purple"], kts: ["KT", "purple"], swift: ["SW", "orange"],
  go: ["GO", "teal"], c: ["C", "blue"], h: ["H", "purple"], cpp: ["C++", "blue"],
  cs: ["C#", "green"], php: ["PHP", "purple"], rb: ["RB", "red"], dart: ["DT", "teal"],
  vue: ["V", "green"], svelte: ["S", "orange"],
  json: ["json", "yellow"], jsonc: ["json", "yellow"], md: ["markdown", "blue"],
  html: ["code", "orange"], xml: ["code", "orange"], css: ["symbol-color", "purple"],
  scss: ["symbol-color", "pink"], less: ["symbol-color", "blue"],
  yml: ["list-tree", "pink"], yaml: ["list-tree", "pink"], toml: ["settings-gear", "orange"],
  ini: ["settings-gear", "grey"], conf: ["settings-gear", "grey"],
  sh: ["terminal-bash", "green"], ps1: ["terminal-powershell", "blue"], bat: ["terminal-cmd", "green"],
  cmd: ["terminal-cmd", "green"], sql: ["database", "pink"], db: ["database", "pink"],
  png: ["file-media", "teal"], jpg: ["file-media", "teal"], jpeg: ["file-media", "teal"],
  gif: ["file-media", "teal"], webp: ["file-media", "teal"], ico: ["file-media", "teal"],
  svg: ["file-media", "orange"], mp4: ["device-camera-video", "purple"], mp3: ["music", "purple"],
  pdf: ["file-pdf", "red"], zip: ["file-zip", "yellow"], jar: ["file-zip", "red"],
  apk: ["package", "green"], aab: ["package", "green"], exe: ["file-binary", "grey"],
  dll: ["file-binary", "grey"], log: ["output", "grey"], txt: ["file-text", "grey"],
  pem: ["key", "yellow"], key: ["key", "yellow"], jks: ["key", "yellow"],
};

/** Names that say more than their ending does. */
const byName = (name: string): Look | undefined => {
  if (name.startsWith(".git")) return ["git-commit", "orange"];
  if (name.startsWith(".env")) return ["lock", "yellow"];
  if (name.startsWith("readme")) return ["book", "blue"];
  if (name.startsWith("license")) return ["law", "yellow"];
  if (name.startsWith("dockerfile") || name.startsWith("docker-compose")) return ["server", "blue"];
  if (name === "package.json") return ["package", "green"];
  if (name === "cargo.toml") return ["package", "orange"];
  if (name.endsWith(".lock") || name.endsWith("-lock.json")) return ["lock", "grey"];
  if (/\.(test|spec)\.\w+$/.test(name)) return ["beaker", "green"];
  return undefined;
};

export function FileIcon(props: { path: string }) {
  const look = (): Look => {
    const name = props.path.slice(Math.max(props.path.lastIndexOf("/"), props.path.lastIndexOf("\\")) + 1).toLowerCase();
    const ending = name.slice(name.lastIndexOf(".") + 1);
    const known = Object.hasOwn(SOURCE, ending) ? SOURCE[ending] : undefined;
    return byName(name) ?? known ?? ["file", "grey"];
  };
  const letters = () => /^[A-Z][A-Z+#]{0,2}$/.test(look()[0]);
  return (
    <i
      class={`ftype hue-${look()[1]} ${letters() ? "letters" : `icon codicon codicon-${look()[0]}`}`}
      // Drawn by the style sheet, so that the letters are not part of the text of the row.
      data-mark={letters() ? look()[0] : undefined}
      aria-hidden="true"
    />
  );
}

/** Folders that are built or fetched, which are seldom looked into. */
const QUIET = new Set([".git", ".github", "node_modules", "target", "dist", "build"]);

export function FolderIcon(props: { name: string; open: boolean }) {
  const hue = () => (QUIET.has(props.name.toLowerCase()) ? "grey" : "yellow");
  return <i class={`ftype hue-${hue()} icon codicon codicon-${props.open ? "folder-opened" : "folder"}`} aria-hidden="true" />;
}
