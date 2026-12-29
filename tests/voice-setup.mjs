// Run with node --test tests/voice-setup.mjs. No browser or system clipboard.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { setImmediate as tick } from "node:timers/promises";
import { runInNewContext } from "node:vm";

const source = await readFile(new URL("../src/serve/welcome/shortcut.js", import.meta.url), "utf8");
const link = "l".repeat(43), key = "k".repeat(43);

async function page({ secure = false, code = link, confirm = true } = {}) {
  const button = Object.assign(new EventTarget(), {
    setAttribute(name, value) { this[name] = value; },
    removeAttribute(name) { delete this[name]; },
  });
  const message = { dataset: { ready: "ready", working: "working", done: "done", retry: "retry", failed: "failed" } };
  const document = new EventTarget(), window = new EventTarget();
  window.isSecureContext = secure;
  const location = { origin: "http://example.test", pathname: "/ask-setup", hash: "#" + code };
  const calls = [], copies = [];
  const state = { calls, copies, button, message, document, click() { button.dispatchEvent(new Event("click")); } };
  document.getElementById = id => id === "copy" ? button : message;
  document.getSelection = () => ({
    selectAllChildren(node) { assert.equal(node, button); },
    removeAllRanges() {},
  });
  document.execCommand = command => {
    assert.equal(command, "copy");
    if (state.blocked) return false;
    const event = new Event("copy", { cancelable: true });
    event.clipboardData = { setData(type, text) { assert.equal(type, "text/plain"); copies.push(text); } };
    return !document.dispatchEvent(event);
  };
  const clipboard = { writeText: text => new Promise(resolve => {
    state.complete = () => { copies.push(text); resolve(); };
  }) };
  async function fetch(path, options) {
    assert.equal(location.hash, "");
    assert.equal(options.method, "POST");
    assert.equal(options.cache, "no-store");
    assert.equal(options.redirect, "error");
    assert.equal(options.mode, "same-origin");
    calls.push([path, options.body]);
    const first = path === "/ask-setup/prepare";
    return { ok: first || confirm, text: async () => first ? key : "" };
  }
  runInNewContext(source, {
    document, location, window, navigator: { clipboard }, fetch, AbortSignal,
    history: { replaceState(_, __, path) { assert.equal(path, "/ask-setup"); location.hash = ""; } },
    addEventListener: window.addEventListener.bind(window),
    setTimeout(fn) { state.expire = fn; },
  });
  await tick();
  return state;
}

test("one tap copies on HTTP, then enables once and announces success", async () => {
  const p = await page();
  assert.equal(p.message.textContent, "ready");
  assert.deepEqual(p.copies, []);
  p.click();
  p.click();
  await tick();
  assert.deepEqual(p.copies, ["http://example.test/ask/" + key]);
  assert.deepEqual(p.calls, [["/ask-setup/prepare", link], ["/ask-setup/enable", key]]);
  assert.equal(p.message.textContent, "done");
  assert.equal(p.button["aria-disabled"], "true");
  assert.ok(p.document.dispatchEvent(new Event("copy", { cancelable: true })));
});

test("a denied copy can be retried, but an unconfirmed address is never announced as ready to paste", async () => {
  const p = await page({ confirm: false });
  p.blocked = true;
  p.click();
  assert.equal(p.message.textContent, "retry");
  assert.equal(p.calls.length, 1);
  p.blocked = false;
  p.click();
  await tick();
  assert.equal(p.message.textContent, "failed");
  assert.equal(p.calls.length, 2);
});

test("no code, an expired page or leaving during a clipboard write cannot activate a key", async () => {
  const missing = await page({ code: "" });
  missing.click();
  assert.equal(missing.calls.length, 0);
  assert.equal(missing.message.textContent, "failed");
  const stale = await page();
  stale.expire();
  stale.click();
  assert.deepEqual(stale.copies, []);
  const p = await page({ secure: true });
  p.click();
  p.document.hidden = true;
  p.document.dispatchEvent(new Event("visibilitychange"));
  p.complete();
  await tick();
  assert.equal(p.calls.length, 1);
  assert.equal(p.message.textContent, "failed");
});
