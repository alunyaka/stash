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

async function prepare() {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (!tab?.id || !/^https?:\/\//i.test(tab.url || "")) {
    show("status", "Откройте статью на сайте в обычной вкладке и снова нажмите значок Stash.");
    return;
  }
  // The isolated script runs once, in the main frame of the chosen tab.
  const [frame] = await chrome.scripting.executeScript({
    target: { tabId: tab.id },
    files: ["article.js"]
  });
  const result = frame?.result;
  if (!result) throw new Error("Missing article");
  if (result.error) {
    show("status", result.error);
    return;
  }
  const { article, words, excerpt, skipped } = result;
  const edge = navigator.userAgentData?.brands.some(({ brand }) => brand === "Microsoft Edge")
    || navigator.userAgent.includes("Edg/");
  article.app = edge ? "Microsoft Edge" : "Google Chrome";
  show("host", new URL(article.url).host);
  show("title", article.title);
  show("excerpt", excerpt);
  show("words", quantity(words, "слово", "слова", "слов"));
  show("images", quantity(article.images.length, "иллюстрация", "иллюстрации", "иллюстраций"));
  if (skipped) {
    show("warning", "Пропущено изображений — " + skipped +
      ". Сайт мог ограничить доступ. Попробуйте прокрутить статью до конца и открыть Stash Clipper заново.");
  }
  // The Blob belongs to this popup and is released when the popup closes.
  // A normal download link needs neither a downloads permission nor a worker.
  const save = element("save");
  save.download = fileName(article.title);
  save.href = URL.createObjectURL(new Blob([JSON.stringify(article)], {
    type: "application/octet-stream"
  }));
  save.addEventListener("click", () => {
    save.textContent = "Скачать ещё раз";
    show("guide", "После скачивания перетащите файл .stashpage из папки загрузок в Stash.");
  });
  element("status").hidden = true;
  element("article").hidden = false;
}

prepare().catch(() => {
  show("status", "Не удалось прочитать страницу. Проверьте доступ расширения к вкладке и попробуйте снова после загрузки сайта.");
});
