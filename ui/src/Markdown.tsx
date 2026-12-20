import { openUrl } from "@tauri-apps/plugin-opener";
import DOMPurify from "dompurify";
import { Marked, type Token } from "marked";
import { For, createMemo } from "solid-js";

import { openNamed, readPlace } from "./files";
import { pane, projectOf, session, toast } from "./store";
import { t } from "./text";

const escape = (text: string) =>
  text.replace(/[&<>"]/g, (char) => `&#${char.charCodeAt(0)};`);

const marked = new Marked({
  gfm: true,
  breaks: true,
  renderer: {
    code({ text, lang }) {
      const name = escape((lang ?? "").split(/\s/)[0] ?? "");
      return `<div class="code"><div class="code-bar"><span>${name}</span><button type="button" class="copy">${escape(t("copy"))}</button></div><pre><code>${escape(text)}</code></pre></div>`;
    },
    // Remote pictures could report what is being read, so they are shown as links.
    image: ({ href, text }) => `<a href="${escape(href)}">${escape(text || href)}</a>`,
    // Model output is text. Markup in it is shown, not used.
    html: ({ text }) => escape(text),
  },
});

const READS_OWN_WAY = new Set(["P", "LI", "H1", "H2", "H3", "H4", "H5", "H6", "TD", "TH"]);
DOMPurify.addHook("afterSanitizeAttributes", (node) => {
  if (READS_OWN_WAY.has(node.tagName)) node.setAttribute("dir", "auto");
  // The text of a link can claim anything, so its real address shows on hover.
  if (node.tagName === "A") node.setAttribute("title", node.getAttribute("href") ?? "");
  if (node.tagName === "PRE" || node.tagName === "CODE") node.setAttribute("dir", "ltr");
});

/** Finished blocks, so that streaming only renders the last one again. */
const cache = new Map<string, string>();
const MAX_CACHED = 600;

function render(token: Token): string {
  const known = cache.get(token.raw);
  if (known !== undefined) return known;
  const html = DOMPurify.sanitize(marked.parser([token]), {
    ALLOWED_TAGS: [
      ..."a b blockquote br button code del div em h1 h2 h3 h4 h5 h6 hr input li ol p pre".split(" "),
      ..."span strong table tbody td th thead tr ul".split(" "),
    ],
    ALLOWED_ATTR: ["href", "class", "dir", "type", "checked", "disabled", "start", "align"],
  });
  if (cache.size >= MAX_CACHED) cache.delete(cache.keys().next().value!);
  cache.set(token.raw, html);
  return html;
}

export function openLink(address: string) {
  if (/^https?:\/\//i.test(address)) openUrl(address).catch((error) => toast(String(error), true));
}

/** Short code such as `src/a.ts:12`, which often names a file. */
const looksLikeFile = (code: Element) =>
  !code.closest("pre") && /^[^\s<>|*?"]+\.\w{1,10}(:\d+)*$/.test(code.textContent);

/** Opens a file that a conversation or a file mentions, in the project of that place. */
export function openFrom(element: Element, path: string) {
  const at = element.closest<HTMLElement>("[data-pane], [data-session]")?.dataset;
  const id = at?.pane ? projectOf(pane(at.pane))?.id : session(at?.session)?.project;
  let text = path;
  try {
    text = decodeURIComponent(path);
  } catch {
    // A percent sign that means itself.
  }
  if (readPlace(text).path) void openNamed(id, text);
}

function click(event: MouseEvent) {
  const target = event.target as HTMLElement;
  const link = target.closest("a");
  if (link) {
    event.preventDefault();
    const address = link.getAttribute("href") ?? "";
    if (/^[a-z][a-z+.-]+:\/\//i.test(address)) openLink(address);
    else openFrom(link, address);
  }
  const code = target.closest("code");
  if (code && event.ctrlKey && looksLikeFile(code)) openFrom(code, code.textContent);
  const button = target.closest<HTMLElement>("button.copy");
  if (button) {
    const code = button.closest(".code")?.querySelector("code")?.textContent ?? "";
    void navigator.clipboard.writeText(code).then(() => {
      button.textContent = t("copied");
      setTimeout(() => (button.textContent = t("copy")), 1500);
    });
  }
}

export function Markdown(props: { text: string }) {
  const blocks = createMemo(() =>
    marked
      .lexer(props.text)
      .filter((token) => token.type !== "space")
      .map(render),
  );
  return (
    <div
      class="prose"
      onClick={click}
      onMouseOver={({ target }) => {
        if (target instanceof Element && target.tagName === "CODE" && looksLikeFile(target)) {
          target.setAttribute("title", t("ctrlClick"));
        }
      }}
    >
      <For each={blocks()}>{(html) => <div innerHTML={html} />}</For>
    </div>
  );
}
