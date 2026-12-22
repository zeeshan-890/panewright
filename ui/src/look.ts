// How code looks in every editor and comparison.
import { HighlightStyle, LanguageDescription } from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { EditorView } from "@codemirror/view";
import { tags } from "@lezer/highlight";

import { nameOf, wrap } from "./files";
import { isDark } from "./store";

const two = (light: string, dark: string) => `light-dark(${light}, ${dark})`;

// The colours of VS Code's Light Modern and Dark Modern.
const KEYWORD = "var(--syn-keyword)";
const CONTROL = "var(--syn-control)";
const TYPE = "var(--syn-type)";
const CALL = "var(--syn-call)";
const NAME = "var(--syn-name)";
export const colours = HighlightStyle.define([
  { tag: [tags.keyword, tags.modifier, tags.bool, tags.null, tags.self, tags.atom], color: KEYWORD },
  { tag: [tags.controlKeyword, tags.moduleKeyword, tags.operatorKeyword], color: CONTROL },
  { tag: [tags.string, tags.special(tags.string), tags.attributeValue], color: "var(--syn-string)" },
  { tag: [tags.regexp], color: "var(--syn-regexp)" },
  { tag: [tags.escape], color: "var(--syn-escape)" },
  { tag: [tags.number], color: "var(--syn-number)" },
  { tag: [tags.comment, tags.docComment, tags.meta], color: "var(--syn-comment)" },
  { tag: [tags.typeName, tags.className, tags.namespace, tags.macroName], color: TYPE },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName)], color: CALL },
  { tag: [tags.variableName, tags.propertyName, tags.definition(tags.variableName)], color: NAME },
  { tag: [tags.constant(tags.variableName)], color: "var(--syn-constant)" },
  { tag: [tags.tagName], color: "var(--syn-tag)" },
  { tag: [tags.attributeName], color: "var(--syn-attr)" },
  { tag: [tags.heading], color: "var(--syn-tag)", fontWeight: "bold" },
  { tag: [tags.link, tags.url], color: "var(--link)" },
  { tag: [tags.emphasis], fontStyle: "italic" },
  { tag: [tags.strong], fontWeight: "bold" },
  { tag: [tags.strikethrough], textDecoration: "line-through" },
  { tag: [tags.invalid], color: "var(--bad)" },
]);

export const look = EditorView.theme({
  "&": { height: "100%", fontSize: "13px", backgroundColor: "var(--editor)", color: "var(--text)" },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "18px" },
  ".cm-content": { caretColor: "var(--strong)" },
  ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--strong)", borderLeftWidth: "2px" },
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground": {
    background: "color-mix(in srgb, var(--accent) 38%, transparent)",
  },
  ".cm-selectionBackground": { background: "color-mix(in srgb, var(--text) 14%, transparent)" },
  ".cm-selectionMatch": { backgroundColor: "color-mix(in srgb, var(--link) 24%, transparent)" },
  ".cm-activeLine": { backgroundColor: "transparent", boxShadow: "inset 0 0 0 1px color-mix(in srgb, var(--text) 9%, transparent)" },
  ".cm-gutters": { backgroundColor: "var(--editor)", color: "var(--faint)", border: "0" },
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
    outline: "1px solid color-mix(in srgb, var(--text) 45%, transparent)",
  },
  ".cm-searchMatch": { backgroundColor: "var(--find)" },
  ".cm-searchMatch-selected": { backgroundColor: "color-mix(in srgb, var(--warn) 65%, transparent)" },
  ".cm-panels": { backgroundColor: "var(--popup)", color: "var(--text)" },
  ".cm-panels-top": { borderBottom: "1px solid var(--line)" },
  ".cm-panels-bottom": { borderTop: "1px solid var(--line)" },
  ".cm-tooltip": { backgroundColor: "var(--popup)", border: "1px solid var(--edge)", boxShadow: "var(--shadow)" },
  ".cm-tooltip-autocomplete > ul > li[aria-selected]": {
    backgroundColor: "var(--focus-row)",
    color: "var(--strong)",
  },
  ".cm-lintRange": { backgroundImage: "none", paddingBottom: "0" },
  ".cm-lintRange-error": { textDecoration: `underline wavy var(--bad) 1px`, textUnderlineOffset: "3px", textDecorationSkipInk: "none" },
  ".cm-lintRange-warning": { textDecoration: `underline wavy var(--warn) 1px`, textUnderlineOffset: "3px", textDecorationSkipInk: "none" },
  ".cm-lintRange-info": { textDecoration: `underline wavy var(--link) 1px`, textUnderlineOffset: "3px", textDecorationSkipInk: "none" },
  ".cm-lintRange-active": { backgroundColor: "transparent" },
  ".cm-unused": { opacity: "0.6" },
  ".cm-code-link": { color: "var(--link) !important", textDecoration: "underline", cursor: "pointer" },
  ".cm-code-link *": { color: "inherit !important" },
  "&.cm-merge-b .cm-changedLine, .cm-insertedLine": { backgroundColor: "var(--added)" },
  "&.cm-merge-b .cm-changedText": { background: "color-mix(in srgb, var(--good) 30%, transparent)" },
  ".cm-deletedChunk": { backgroundColor: "var(--removed)", paddingInlineStart: "6px" },
  ".cm-deletedChunk .cm-deletedText": { background: "color-mix(in srgb, var(--bad) 28%, transparent)" },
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
  ".cm-deletedChunk button[name=accept]": { background: "var(--accent)", color: "var(--on-accent)" },
  ".cm-deletedChunk button[name=reject]": { background: "var(--chip-strong)", color: "var(--text)" },
});

export const wrapped = () => (wrap() === "on" ? EditorView.lineWrapping : []);
export const bright = (project?: string) => EditorView.darkTheme.of(isDark(project));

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
