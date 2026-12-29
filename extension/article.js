// One isolated execution on a user-selected tab. Read the rendered document
// and already loaded images only. Never fetch resources or change the page.
(async () => {
  "use strict";
  const MiB = 1024 * 1024;
  const MAX_IMAGES = 32;
  const MAX_SIDE = 2560;
  const MAX_TEXT = "Текст статьи больше 1 МБ. Выберите более короткую страницу.";
  const IGNORE = [
    "script", "noscript", "style", "template", "nav", "aside", "footer", "body > header",
    "form", "button", "input", "select", "textarea", "option", "fieldset", "dialog",
    "iframe", "object", "embed", "video", "audio", "canvas", "svg", "math",
    "[hidden]", "[inert]", '[aria-hidden="true"]', '[role="navigation"]',
    '[role="banner"]', '[role="contentinfo"]', '[role="complementary"]',
    '[role="toolbar"]', '[role="menu"]', '[role="dialog"]', '[role="textbox"]',
    '[role="button"]', '[role="search"]', "[contenteditable]:not([contenteditable=false])",
    "#comments", ".comments", ".advertisement", ".social-share", ".related-posts",
    ".cookie-banner", ".breadcrumb", ".breadcrumbs"
  ].join(",");
  const BLOCK = /^(ADDRESS|ARTICLE|BLOCKQUOTE|CAPTION|DD|DIV|DL|DT|FIGCAPTION|FIGURE|HEADER|HR|LI|MAIN|OL|P|SECTION|TR|UL|H[1-6])$/;
  const tick = "\x60";

  function skip(node) {
    if (node.matches(IGNORE)) return true;
    const css = getComputedStyle(node);
    return css.display === "none" || css.visibility === "hidden" ||
      css.contentVisibility === "hidden" || css.opacity === "0";
  }

  function visible(node) {
    for (let el = node; el; el = el.parentElement) {
      if (skip(el)) return false;
    }
    return true;
  }

  function mainContent() {
    const main = Array.from(document.querySelectorAll('main, [role="main"]')).find(visible);
    const scope = main || document.body;
    const articles = scope.querySelectorAll('article, [role="article"], [itemprop="articleBody"]');
    let best = null;
    let length = -1;
    for (const article of articles) {
      if (!visible(article)) continue;
      const count = article.innerText.trim().length;
      if (count > length) {
        best = article;
        length = count;
      }
    }
    // A small article card embedded in a much longer page is rarely the story.
    if (best && (length >= 600 || length * 3 >= scope.innerText.length)) return best;
    return scope;
  }

  function clean(text) {
    // Replace unpaired surrogates produced by malformed DOM strings so the
    // JSON remains valid Unicode even when serialized by Chrome messaging.
    return text.toWellFormed().replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/g, "");
  }

  function shorten(text, limit) {
    const compact = clean(text).replace(/\s+/g, " ").trim();
    return Array.from(compact.slice(0, 2 * limit)).slice(0, limit).join("");
  }

  function webURL(href) {
    if (!href) return null;
    try {
      const url = new URL(href, document.baseURI);
      if (url.protocol !== "http:" && url.protocol !== "https:") return null;
      url.username = "";
      url.password = "";
      // "#section" must not reintroduce a token from the source page's query.
      if (href.trimStart().startsWith("#")) url.search = "";
      return url;
    } catch {
      return null;
    }
  }

  function escapeText(text) {
    // Escape before formatting. The backslash also excludes a literal hash
    // from Stash's tag parser, independently of the Markdown renderer.
    return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
      .replace(/[\\\x60*_[\]#~|!]/g, "\\$&");
  }

  function plain(node) {
    if (node.nodeType === Node.TEXT_NODE) return clean(node.data);
    if (node.nodeType !== Node.ELEMENT_NODE || skip(node)) return "";
    if (node.tagName === "BR") return "\n";
    return Array.from(node.childNodes, plain).join("");
  }

  function fence(text, minimum) {
    let n = minimum;
    for (const run of text.matchAll(/\x60+/g)) n = Math.max(n, run[0].length + 1);
    return tick.repeat(n);
  }

  function extract(root, heading) {
    const blocks = [];
    let line = [];
    let prefix = "";
    let chars = 0;
    let words = 0;
    let links = 0;
    let excerpt = "";
    const counters = new WeakMap();

    function account(text) {
      chars += text.length;
      if (chars > MiB) throw new RangeError(MAX_TEXT);
      words += text.match(/[\p{L}\p{N}]+/gu)?.length || 0;
      if (excerpt.length < 240) excerpt += text.slice(0, 240);
    }

    function flush() {
      const text = line.join("").trim();
      line = [];
      if (text) {
        // Only real HTML lists create list markers. A literal "- [ ]" must
        // never turn an article into a task. BR uses Markdown hard breaks.
        const safe = text.replace(/^(?=[+\-=])/gm, "\\")
          .replace(/^(\d{1,9})([.)])(?=\s)/gm, "$1\\$2");
        blocks.push(prefix + safe);
        if (excerpt.length < 240) excerpt += " ";
        prefix = "";
      }
    }

    function visit(node, depth) {
      if (node.nodeType === Node.TEXT_NODE) {
        const text = clean(node.data).replace(/\s+/gu, " ");
        account(text);
        line.push(escapeText(text));
        return;
      }
      if (node.nodeType !== Node.ELEMENT_NODE || node === heading || skip(node)) return;
      if (depth > 160) throw new RangeError("Страница слишком сложная для сохранения.");
      const tag = node.tagName;
      if (tag === "BR") {
        line.push("  \n");
        if (excerpt.length < 240) excerpt += " ";
        return;
      }
      if (tag === "IMG") {
        // An image is always its own block, even inside links, lists or text.
        flush();
        const alt = shorten(node.alt, 200).replace(/\[/g, "(").replace(/\]/g, ")");
        blocks.push({ node, src: node.currentSrc, alt: escapeText(alt) });
        return;
      }
      if (tag === "PRE" || tag === "CODE") {
        const code = plain(node).replace(/\r\n?/g, "\n");
        if (!code.trim()) return;
        if (tag === "PRE") flush();
        account(code);
        if (tag === "PRE") {
          if (excerpt.length < 240) excerpt += " ";
          const language = node.querySelector("code")?.className.match(/\blanguage-([\w+#-]{1,32})\b/)?.[1] || "";
          const mark = fence(code, 3);
          blocks.push(mark + language + "\n" + code + (code.endsWith("\n") ? "" : "\n") + mark);
        } else {
          const mark = fence(code, 1);
          const pad = /^[ \x60]|[ \x60]$/.test(code) ? " " : "";
          line.push(mark + pad + code.replace(/\n/g, " ") + pad + mark);
        }
        return;
      }

      const block = BLOCK.test(tag);
      if (block) flush();
      if (/^H[1-6]$/.test(tag)) prefix = "#".repeat(Math.max(2, Number(tag[1]))) + " ";
      if (tag === "BLOCKQUOTE") prefix = "> ";
      if (tag === "LI") {
        const list = node.parentElement;
        if (list.tagName === "OL") {
          const first = list.reversed && !list.hasAttribute("start")
            ? list.querySelectorAll(":scope > li").length : list.start;
          const index = node.hasAttribute("value") ? node.value : (counters.get(list) ?? first);
          counters.set(list, index + (list.reversed ? -1 : 1));
          prefix = String(index) + ". ";
        } else {
          prefix = "- ";
        }
      }
      if ((tag === "TD" || tag === "TH") && node.previousElementSibling) line.push(" · ");

      const before = line;
      const start = line.length;
      for (const child of node.childNodes) {
        if (tag === "DETAILS" && !node.open && child.tagName !== "SUMMARY") continue;
        visit(child, depth + 1);
      }
      if (block) {
        flush();
        prefix = "";
      } else if (line === before && /^(A|STRONG|B|EM|I)$/.test(tag)) {
        const raw = line.splice(start).join("");
        const text = raw.trim();
        if (!text || text.includes("\n")) {
          line.push(raw);
          return;
        }
        let formatted = text;
        if (tag === "A") {
          const url = webURL(node.getAttribute("href"));
          if (url) {
            if (++links > 4096) throw new RangeError("В статье больше 4096 ссылок.");
            const dest = url.href.replace(/\(/g, "%28").replace(/\)/g, "%29")
              .replace(/\\/g, "%5C").replace(/&/g, "&amp;");
            chars += dest.length;
            if (chars > MiB) throw new RangeError(MAX_TEXT);
            formatted = "[" + text + "](" + dest + ")";
          }
        } else {
          const mark = tag === "B" || tag === "STRONG" ? "**" : "*";
          formatted = mark + text + mark;
        }
        const offset = raw.indexOf(text);
        line.push(raw.slice(0, offset) + formatted + raw.slice(offset + text.length));
      }
    }

    visit(root, 0);
    flush();
    return { blocks, words, excerpt: shorten(excerpt, 240) };
  }

  async function picture({ node, src }, remaining) {
    if (!src || src !== node.currentSrc || !node.complete || !node.naturalWidth || !node.naturalHeight) return null;
    const canvas = document.createElement("canvas");
    try {
      const { naturalWidth: w, naturalHeight: h } = node;
      const ratio = Math.min(1, MAX_SIDE / Math.max(w, h));
      canvas.width = Math.max(1, Math.round(w * ratio));
      canvas.height = Math.max(1, Math.round(h * ratio));
      canvas.getContext("2d").drawImage(node, 0, 0, canvas.width, canvas.height);
      const blob = await new Promise(resolve => canvas.toBlob(resolve, "image/png"));
      if (!blob || blob.size > Math.min(remaining, 8 * MiB)) return null;
      const png = await new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result.split(",")[1]);
        reader.onerror = reject;
        reader.readAsDataURL(blob);
      });
      return { png, size: blob.size };
    } catch {
      // A cross-origin image without CORS taints the canvas. Never bypass it
      // or retry a download. The caller retains the image description.
      return null;
    } finally {
      canvas.width = canvas.height = 0;
    }
  }

  try {
    const source = webURL(location.href);
    if (!source || !document.body) return { error: "Поддерживаются только веб-страницы HTTP и HTTPS." };
    source.search = "";
    source.hash = "";
    const url = source.href.length <= 4096 ? source.href : source.origin + "/";
    const root = mainContent();
    const heading = Array.from(root.querySelectorAll("h1")).find(visible);
    const title = shorten((heading && plain(heading).trim()) || document.title, 256) || source.hostname;
    const { blocks, words, excerpt } = extract(root, heading);
    if (!words) return { error: "На этой странице не нашлось текста статьи." };

    const images = [];
    const output = ["# " + escapeText(title)];
    let skipped = 0;
    let remaining = 24 * MiB;
    for (const block of blocks) {
      if (typeof block === "string") {
        output.push(block);
        continue;
      }
      const image = images.length < MAX_IMAGES && remaining ? await picture(block, remaining) : null;
      if (!image) {
        if (block.alt) output.push("*" + block.alt + "*");
        skipped++;
        continue;
      }
      let token;
      do {
        token = Array.from(crypto.getRandomValues(new Uint8Array(16)),
          n => n.toString(16).padStart(2, "0")).join("");
      } while (images.some(item => item.token === token));
      remaining -= image.size;
      images.push({ token, png: image.png });
      output.push("![" + block.alt + "](stash-image:" + token + ")");
    }
    const markdown = output.join("\n\n");
    if (new TextEncoder().encode(markdown).length > MiB) return { error: MAX_TEXT };
    return { article: { version: 1, title, url, markdown, images }, words, excerpt, skipped };
  } catch (error) {
    return { error: error instanceof RangeError ? error.message : "Не удалось разобрать структуру страницы." };
  }
})();
