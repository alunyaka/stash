"use strict";

const element = id => document.getElementById(id);
const show = (id, value) => {
  const node = element(id);
  node.textContent = value;
  node.hidden = false;
};

function fileName(title) {
  // A fixed prefix avoids Windows device names such as NUL and COM1.
  const short = Array.from(title).slice(0, 80).join("");
  return "Stash - " + short.replace(/[<>:"/\\|?*]/g, "-") + ".stashpage";
}

function quantity(count, singular, few, many) {
  const forms = { one: singular, few, many };
  const form = forms[new Intl.PluralRules("ru").select(count)] || many;
  return count.toLocaleString("ru-RU") + " " + form;
}

function render({ ok, title, detail, preview, article }) {
  element("status").dataset.state = ok ? "saved" : "error";
  show("status", title);
  if (detail) show("detail", detail);
  if (preview) {
    show("host", preview.host);
    show("title", preview.title);
    show("excerpt", preview.excerpt);
    show("words", quantity(preview.words, "слово", "слова", "слов"));
    show("images", quantity(preview.images, "иллюстрация", "иллюстрации", "иллюстраций"));
    if (preview.skipped) {
      show("warning", "Пропущено изображений — " + preview.skipped +
        ". Сайт мог ограничить доступ или картинки ещё не загрузились.");
    }
    element("article").hidden = false;
  }
  if (!ok && article) {
    const save = element("save");
    save.download = fileName(article.title);
    // The browser creates a file only on a deliberate click. This URL dies
    // with the popup. No download permission or browser download API needed.
    save.href = URL.createObjectURL(new Blob([JSON.stringify(article)], {
      type: "application/octet-stream"
    }));
    element("fallback").hidden = false;
  }
}

async function prepare() {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (!tab?.id || !/^https?:\/\//i.test(tab.url || "")) {
    render({ title: "Статья недоступна", detail: "Откройте сайт в обычной вкладке и нажмите значок Stash." });
    return;
  }
  const response = await chrome.runtime.sendMessage({ action: "save", tabId: tab.id });
  render(response);
}

prepare().catch(() => {
  render({ title: "Нет подтверждения от Stash", detail: "Проверьте заметки перед повторной попыткой. Если ошибка повторяется, обновите расширение." });
});
