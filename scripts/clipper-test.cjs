// Run with Node, without requiring a browser profile or a running copy of Stash.
const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const load = name => fs.readFileSync(path.join(__dirname, "../extension", name), "utf8");
const manifest = JSON.parse(load("manifest.json"));
const id = createHash("sha256").update(Buffer.from(manifest.key, "base64")).digest("hex")
  .slice(0, 32).replace(/./g, digit => "abcdefghijklmnop"[parseInt(digit, 16)]);
const url = "https://example.org/story";

test("unpacked extension ID and permissions", () => {
  assert.equal(id, "edfigockbkgcjaaoblhcfmbkghbbpgcf");
  assert.deepEqual(manifest.permissions.sort(), ["activeTab", "nativeMessaging", "scripting"]);
  assert.equal(manifest.host_permissions, undefined);
});

function browser({ edge = false, extractionError, page = url } = {}) {
  const sends = [], badges = [], answers = [], files = [];
  let listener;
  const runtime = {
    id, getURL: name => "chrome-extension://" + id + "/" + name,
    onMessage: { addListener: handler => listener = handler },
    sendNativeMessage(host, payload, done) {
      sends.push({ host, payload });
      answers.push((reply, error) => {
        runtime.lastError = error && { message: error };
        done(reply);
        delete runtime.lastError;
      });
    }
  };
  const chrome = {
    runtime,
    action: {
      setBadgeText: async ({ text }) => badges.push(text),
      setTitle: async () => {},
      setBadgeBackgroundColor: async () => {}
    },
    tabs: { query: async () => [{ id: 7, url: page }] },
    scripting: {
      executeScript: async ({ target, files }) => {
        assert.equal(target.tabId, 7);
        assert.equal(files[0], "article.js");
        const article = { version: 1, url, title: "A/B", markdown: "# A/B", images: [] };
        return [{ documentId: "main", result: { article, words: 2, skipped: 1, excerpt: "A/B", error: extractionError } }];
      }
    }
  };
  const sender = { id, url: runtime.getURL("popup.html") };
  const request = { action: "save", tabId: 7 };
  runtime.sendMessage = message => new Promise(resolve => {
    assert.equal(listener(message, sender, resolve), true);
  });
  vm.runInNewContext(load(manifest.background.service_worker), {
    chrome, URL, clearTimeout, setTimeout: (fn, ms) => setTimeout(fn, ms).unref(),
    navigator: { userAgent: edge ? "Edg/123" : "Chrome/123" }
  });
  const popup = () => {
    const ui = {};
    for (const match of load("popup.html").matchAll(/\bid="([^"]+)"/g)) {
      ui[match[1]] = { hidden: true, dataset: {} };
    }
    class DownloadURL extends URL {
      static createObjectURL(blob) { files.push(blob); return "blob:mock"; }
    }
    vm.runInNewContext(load("popup.js"), {
      chrome, Blob, URL: DownloadURL, document: { getElementById: name => ui[name] }
    });
    return ui;
  };
  return { listener, request, answers, sends, badges, files, popup, save: () => runtime.sendMessage(request) };
}
const flush = () => new Promise(resolve => setImmediate(resolve));

test("click saves once, subsequent clicks share a pending write, closed popup does not cancel it", async () => {
  const b = browser();
  b.popup(); // offscreen once the user goes back to reading
  await flush();
  assert.equal(b.listener(b.request, { id, url: "chrome-extension://" + id + "/popup.html" },
    () => { throw new Error("popup closed"); }), true);
  const response = b.save();
  const visible = b.popup();
  await flush();
  assert.equal(b.sends.length, 1);
  assert.equal(b.sends[0].host, "com.stash.clipper");
  assert.equal(b.sends[0].payload.app, "Google Chrome");
  assert.equal(b.sends[0].payload.markdown, "# A/B");
  assert.equal(b.sends[0].payload.skipped, undefined);
  assert.equal(visible.fallback.hidden, true);
  assert.equal(b.badges.at(-1), "…");
  b.answers[0]({ ok: true });
  assert.equal((await response).article, undefined);
  await flush();
  assert.equal(b.badges.at(-1), "✓");
  assert.equal(visible.status.dataset.state, "saved");
  assert.match(visible.warning.textContent, /Пропущено/);
  assert.equal((await b.save()).ok, true);
  assert.equal(b.sends.length, 1);
  assert.equal(b.files.length, 0);
});

test("failed or unconfirmed delivery offers a manual file, never retries", async () => {
  for (const [reply, error, hint] of [
    [undefined, "Specified native messaging host not found.", /Подключить Stash Clipper/],
    [undefined, "Access to the specified native messaging host is forbidden.", /режиме разработчика/],
    [undefined, "Native host has exited.", /Проверьте заметки/],
    [{ ok: false, uncertain: true, error: "Таймаут" }, undefined, /Проверьте заметки/],
    [{ ok: "yes" }, undefined, /Проверьте заметки/],
    [{ ok: false, error: "Библиотека занята" }, undefined, /Библиотека занята/]
  ]) {
    const b = browser({ edge: true });
    const ui = b.popup();
    await flush();
    b.answers[0](reply, error);
    await flush();
    assert.equal(ui.status.dataset.state, "error");
    assert.match(ui.detail.textContent, hint);
    assert.equal(b.badges.at(-1), "!");
    assert.equal(b.sends.length, 1);
    assert.equal(b.sends[0].payload.app, "Microsoft Edge");
    assert.equal(ui.fallback.hidden, false);
    assert.equal(ui.save.download, "Stash - A-B.stashpage");
    assert.deepEqual(JSON.parse(await b.files[0].text()), b.sends[0].payload);
  }
});

test("untrusted sender, restricted page and unsuccessful extraction do not write", async () => {
  for (const options of [{ page: "chrome://settings" }, { extractionError: "Слишком длинная статья" }]) {
    const b = browser(options);
    assert.equal(b.listener(b.request, { id, url }, () => assert.fail()), false);
    const ui = b.popup();
    await flush();
    assert.equal(ui.status.dataset.state, "error");
    assert.equal(b.sends.length, 0);
    assert.equal(b.files.length, 0);
  }
});
