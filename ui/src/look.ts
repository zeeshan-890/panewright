// How code looks in every editor and comparison.
import { HighlightStyle, LanguageDescription } from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { EditorView } from "@codemirror/view";
import { tags } from "@lezer/highlight";

import { nameOf, wrap } from "./files";
import { isDark } from "./store";

const two = (light: string, dark: string) => `light-dark(${light}, ${dark})`;

// The colours of VS Code's Light Modern and Dark Modern.
const KEYWORD = two("#0000ff", "#569cd6");
const CONTROL = two("#af00db", "#c586c0");
const TYPE = two("#267f99", "#4ec9b0");
const CALL = two("#795e26", "#dcdcaa");
const NAME = two("#001080", "#9cdcfe");
export const colours = HighlightStyle.define([
  { tag: [tags.keyword, tags.modifier, tags.bool, tags.null, tags.self, tags.atom], color: KEYWORD },
  { tag: [tags.controlKeyword, tags.moduleKeyword, tags.operatorKeyword], color: CONTROL },
  { tag: [tags.string, tags.special(tags.string), tags.attributeValue], color: two("#a31515", "#ce9178") },
  { tag: [tags.regexp], color: two("#811f3f", "#d16969") },
  { tag: [tags.escape], color: two("#ee0000", "#d7ba7d") },
  { tag: [tags.number], color: two("#098658", "#b5cea8") },
  { tag: [tags.comment, tags.docComment, tags.meta], color: two("#008000", "#6a9955") },
  { tag: [tags.typeName, tags.className, tags.namespace, tags.macroName], color: TYPE },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName)], color: CALL },
  { tag: [tags.variableName, tags.propertyName, tags.definition(tags.variableName)], color: NAME },
  { tag: [tags.constant(tags.variableName)], color: two("#0070c1", "#4fc1ff") },
  { tag: [tags.tagName], color: two("#800000", "#569cd6") },
  { tag: [tags.attributeName], color: two("#e50000", "#9cdcfe") },
  { tag: [tags.heading], color: two("#800000", "#569cd6"), fontWeight: "bold" },
  { tag: [tags.link, tags.url], color: "var(--link)" },
  { tag: [tags.emphasis], fontStyle: "italic" },
  { tag: [tags.strong], fontWeight: "bold" },
  { tag: [tags.strikethrough], textDecoration: "line-through" },
  { tag: [tags.invalid], color: "var(--bad)" },
]);

export const look = EditorView.theme({
  "&": { height: "100%", fontSize: "13px", backgroundColor: "var(--editor)", color: two("#3b3b3b", "#d4d4d4") },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "18px" },
  ".cm-content": { caretColor: two("#000000", "#aeafad") },
  ".cm-cursor, .cm-dropCursor": { borderLeftColor: two("#000000", "#aeafad"), borderLeftWidth: "2px" },
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground": {
    background: two("#add6ff", "#264f78"),
  },
  ".cm-selectionBackground": { background: two("#e5ebf1", "#3a3d41") },
  ".cm-selectionMatch": { backgroundColor: two("#add6ff80", "#add6ff26") },
  ".cm-activeLine": { backgroundColor: "transparent", boxShadow: `inset 0 0 0 1px ${two("#eeeeee", "#282828")}` },
  ".cm-gutters": { backgroundColor: "var(--editor)", color: two("#6e7681", "#6e7681"), border: "0" },
  ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--text)" },
  ".cm-lineNumbers .cm-gutterElement": { minWidth: "40px", paddingInline: "8px 4px" },
  ".cm-points .cm-gutterElement": { width: "18px", display: "grid", placeItems: "center", cursor: "pointer" },
  ".cm-points .cm-gutterElement:empty:hover::before, .cm-dot::before": {
    content: '""',
    display: "block",
    width: "10px",
    height: "10px",
    borderRadius: "50%",
    boxSizing: "border-box",
    background: two("#e51400", "#e51400"),
  },
  ".cm-points .cm-gutterElement:empty:hover::before": { opacity: "0.4" },
  ".cm-dot": { display: "grid", placeItems: "center", position: "relative" },
  ".cm-dot.here:not(.plain, .log, .condition)::before, .cm-dot.caller:not(.plain, .log, .condition)::before": { display: "none" },
  ".cm-dot.log::before": { borderRadius: "0", rotate: "45deg", scale: "0.85" },
  ".cm-dot.condition::before": { boxShadow: `inset 0 0 0 3px ${two("#e51400", "#e51400")}`, background: "#ffffff" },
  ".cm-dot.off::before": { background: two("#848484", "#848484"), boxShadow: "none" },
  ".cm-dot.refused::before": { background: "transparent", boxShadow: `inset 0 0 0 1.5px ${two("#848484", "#848484")}` },
  ".cm-dot.here::after, .cm-dot.caller::after": {
    content: '""',
    position: "absolute",
    width: "10px",
    height: "12px",
    clipPath: "polygon(0 0, 55% 0, 100% 50%, 55% 100%, 0 100%)",
    background: two("#be8700", "#ffcc00"),
  },
  ".cm-dot:is(.plain, .log, .condition):is(.here, .caller)::after": { scale: "0.6" },
  ".cm-dot.caller::after": { background: two("#007100", "#89d185") },
  ".cm-paused": { backgroundColor: two("#ffff6673", "#ffff0033") },
  ".cm-paused.caller": { backgroundColor: two("#cee7ce73", "#7abd7a4d") },
  ".cm-foldGutter .cm-gutterElement": { color: "var(--faint)", cursor: "default" },
  ".cm-foldPlaceholder": { background: "var(--selected)", border: "0", color: "var(--faint)", paddingInline: "4px" },
  "&.cm-focused .cm-matchingBracket": {
    backgroundColor: "transparent",
    outline: `1px solid ${two("#b9b9b9", "#888888")}`,
  },
  ".cm-searchMatch": { backgroundColor: two("#ea5c0055", "#ea5c0055") },
  ".cm-searchMatch-selected": { backgroundColor: two("#a8ac94", "#9e6a03") },
  ".cm-panels": { backgroundColor: "var(--popup)", color: "var(--text)" },
  ".cm-panels-top": { borderBottom: "1px solid var(--line)" },
  ".cm-panels-bottom": { borderTop: "1px solid var(--line)" },
  ".cm-tooltip": { backgroundColor: "var(--popup)", border: "1px solid var(--edge)", boxShadow: "var(--shadow)" },
  ".cm-tooltip-autocomplete > ul > li[aria-selected]": {
    backgroundColor: two("#e8e8e8", "#04395e"),
    color: "var(--strong)",
  },
  ".cm-lintRange": { backgroundImage: "none", paddingBottom: "0" },
  ".cm-lintRange-error": { textDecoration: `underline wavy ${two("#e51400", "#f14c4c")} 1px`, textUnderlineOffset: "3px", textDecorationSkipInk: "none" },
  ".cm-lintRange-warning": { textDecoration: `underline wavy ${two("#bf8803", "#cca700")} 1px`, textUnderlineOffset: "3px", textDecorationSkipInk: "none" },
  ".cm-lintRange-info": { textDecoration: `underline wavy ${two("#1a85ff", "#3794ff")} 1px`, textUnderlineOffset: "3px", textDecorationSkipInk: "none" },
  ".cm-lintRange-active": { backgroundColor: "transparent" },
  ".cm-unused": { opacity: "0.6" },
  ".cm-code-link": { color: "var(--link) !important", textDecoration: "underline", cursor: "pointer" },
  ".cm-code-link *": { color: "inherit !important" },
  "&.cm-merge-b .cm-changedLine, .cm-insertedLine": { backgroundColor: "var(--added)" },
  "&.cm-merge-b .cm-changedText": { background: two("#9ccc2c55", "#9ccc2c40") },
  ".cm-deletedChunk": { backgroundColor: "var(--removed)", paddingInlineStart: "6px" },
  ".cm-deletedChunk .cm-deletedText": { background: two("#ff000033", "#ff000040") },
  ".cm-changedLineGutter": { background: "var(--good)" },
  ".cm-deletedLineGutter": { background: "var(--bad)" },
  ".cm-deletedChunk .cm-chunkButtons": { insetInlineEnd: "8px", display: "flex", gap: "4px" },
  ".cm-deletedChunk button": {
    font: '12px "Segoe UI", sans-serif',
    padding: "1px 8px",
    borderRadius: "2px",
    margin: "0",
    cursor: "default",
  },
  ".cm-deletedChunk button[name=accept]": { background: "var(--accent)", color: "#fff" },
  ".cm-deletedChunk button[name=reject]": { background: two("#e5e5e5", "#3c3c3c"), color: "var(--text)" },
});

export const wrapped = () => (wrap() === "on" ? EditorView.lineWrapping : []);
export const bright = () => EditorView.darkTheme.of(isDark());

/** Names of languages that have no ending of their own in the list. */
export const languageOf = (path: string) => {
  const name = nameOf(path);
  return (
    LanguageDescription.matchFilename(languages, name) ??
    (/^(\.env|\.gitignore|\.editorconfig|\.npmrc)/i.test(name)
      ? LanguageDescription.matchLanguageName(languages, "properties")
      : null)
  );
};
