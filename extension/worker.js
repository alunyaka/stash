"use strict";

// The popup can disappear as soon as the user clicks back into the article.
// Own extraction and delivery here. No page data is written to browser storage.
const pending = new Map();
const recentlySaved = new Set();
const resetTimers = new Map();
const unavailable = "Обновите Stash и выберите в нём «Настройки → Источники → Подключить Stash Clipper».";
const forbidden = "Если обновляете Stash Clipper, удалите старое расширение и загрузите новую распакованную версию в режиме разработчика. Доступ также может ограничивать политика браузера.";
const unconfirmed = "Проверьте заметки перед повторной попыткой. Статья могла сохраниться.";
const readError = "Не удалось прочитать статью. Дождитесь загрузки страницы и проверьте доступ расширения к вкладке.";

function badge(tabId, text, color, title) {
  // The tab may have closed. A badge error must not interrupt a save.
  chrome.action.setBadgeBackgroundColor({ tabId, color }).catch(() => {});
  chrome.action.setBadgeText({ tabId, text }).catch(() => {});
  chrome.action.setTitle({ tabId, title }).catch(() => {});
}

function finish(tabId, result) {
  pending.delete(tabId);
  const note = result.preview?.skipped ? " · Есть пропущенные изображения" : "";
  if (result.ok) {
    badge(tabId, "✓", "#19704e", "Сохранено в Stash" + note);
  } else {
    badge(tabId, "!", "#b43534", result.title);
  }
  resetTimers.set(tabId, setTimeout(() => {
    badge(tabId, "", "#55555c", "Сохранить статью в Stash");
    resetTimers.delete(tabId);
  }, 6000));
}

function remember(documentId) {
  // Ignore rapid reopens on this document, never keep the site or its content.
  if (!documentId) return;
  recentlySaved.add(documentId);
  setTimeout(() => recentlySaved.delete(documentId), 2500);
}

function deliver(article) {
  return new Promise(resolve => {
    chrome.runtime.sendNativeMessage("com.stash.clipper", article, reply => {
      const error = chrome.runtime.lastError;
      if (error && /forbidden/i.test(error.message)) {
        resolve({ ok: false, title: "Нет доступа к Stash", detail: forbidden });
      } else if (error && /not found|not registered|not installed|failed to start/i.test(error.message)) {
        resolve({ ok: false, title: "Stash не подключён", detail: unavailable });
      } else if (!error && reply?.ok === true) {
        resolve({ ok: true, title: "Сохранено в Stash" });
      } else if (!error && reply?.ok === false && !reply.uncertain && typeof reply.error === "string" && reply.error) {
        resolve({ ok: false, title: "Статья не сохранена", detail: reply.error });
      } else {
        // A closed channel is not proof of failure. Never resubmit automatically.
        resolve({ ok: false, title: "Нет подтверждения от Stash", detail: unconfirmed });
      }
    });
  });
}

async function capture(tabId) {
  const [frame] = await chrome.scripting.executeScript({
    target: { tabId },
    files: ["article.js"]
  });
  if (!frame?.result || frame.result.error) {
    return { ok: false, title: "Статья недоступна", detail: frame?.result?.error || readError };
  }
  if (recentlySaved.has(frame.documentId)) {
    return { ok: true, title: "Эта статья уже сохранена" };
  }
  const { article, words, excerpt, skipped } = frame.result;
  const edge = navigator.userAgentData?.brands.some(({ brand }) => brand === "Microsoft Edge")
    || navigator.userAgent.includes("Edg/");
  article.app = edge ? "Microsoft Edge" : "Google Chrome";
  const preview = {
    host: new URL(article.url).host, title: article.title, images: article.images.length,
    words, excerpt, skipped
  };
  const status = await deliver(article).catch(() => ({
    ok: false, title: "Нет подтверждения от Stash", detail: unconfirmed
  }));
  if (status.ok) {
    remember(frame.documentId);
    return { ...status, preview };
  }
  // A manual file is an explicit fallback only, offered to the current popup.
  return { ...status, preview, article };
}

chrome.runtime.onMessage.addListener((request, sender, respond) => {
  if (sender.id !== chrome.runtime.id || sender.url !== chrome.runtime.getURL("popup.html") ||
      request?.action !== "save" || !Number.isInteger(request.tabId) || request.tabId < 0) {
    return false;
  }
  const { tabId } = request;
  if (!pending.has(tabId)) {
    clearTimeout(resetTimers.get(tabId));
    resetTimers.delete(tabId);
    badge(tabId, "…", "#55555c", "Сохраняем статью в Stash…");
    const job = capture(tabId).catch(() => ({
      ok: false, title: "Статья недоступна", detail: readError
    }));
    pending.set(tabId, job);
    job.then(result => finish(tabId, result));
  }
  // Reopening the popup mid-save joins the same operation, not a second write.
  pending.get(tabId).then(respond).catch(() => {}); // popup closed
  return true;
});
