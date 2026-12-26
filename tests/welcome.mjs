// Run with node --test tests/welcome.mjs. Only the fake page sees the sample text.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { setImmediate as tick } from "node:timers/promises";
import { runInNewContext } from "node:vm";

const source = await readFile(new URL("../src/serve/welcome/page.js", import.meta.url), "utf8");

async function page(secure = true) {
  const nodes = new Map(), timers = new Map();
  const document = new EventTarget();
  const get = document.getElementById = id => {
    if (!nodes.has(id)) nodes.set(id, Object.assign(new EventTarget(), {
      hidden: id !== "waiting", value: "", textContent: id, dataset: { lost: "lost", byHand: "manual" },
      focus() { document.activeElement = this; }, contains() { return false; }, setAttribute() {}, removeAttribute() {},
      querySelector: tag => get(id + tag), setSelectionRange() {},
    }));
    return nodes.get(id);
  };
  let now = 0, finish;
  const server = { step: "waiting", round: "one", remaining_ms: 10000, asks: null, answered: false };
  const calls = [];
  async function fetch(path) {
    calls.push(path);
    if (path === "/invite") {
      server.step = "invited";
      return { ok: true, json: () => ({ ...server, text: "sample" }) };
    }
    assert.equal(path, "/step");
    return { ok: !server.error, status: server.error, json: () => ({ ...server }) };
  }
  let manual = 0;
  document.execCommand = () => { manual++; return false; };
  const clipboard = { writeText: () => new Promise((resolve, reject) => {
    finish = ok => ok ? resolve() : reject();
  }) };
  runInNewContext(source, {
    document, location: { hash: "#" + "a".repeat(22) }, history: { replaceState() {} },
    addEventListener() {}, fetch, window: { isSecureContext: secure }, navigator: { clipboard },
    Date: { now: () => now },
    setTimeout(fn, ms) { timers.set(fn, ms); return fn; },
    clearTimeout(fn) { timers.delete(fn); },
  });
  await tick();
  get("ask").dispatchEvent(new Event("submit"));
  await tick();
  assert.equal(get("invited").hidden, false);
  assert.equal(calls.filter(path => path === "/invite").length, 1);
  return {
    get, server, calls, manual: () => manual,
    copy() { get("copy").dispatchEvent(new Event("click")); },
    async finish(ok = true) { finish(ok); await tick(); },
    async poll() { for (const [fn, ms] of [...timers]) if (ms === 1000) fn(); await tick(); },
    expire() { now += 10000; timers.forEach((ms, fn) => { if (ms === 10000) fn(); }); },
  };
}

test("using the invitation clears the text and keeps checking for a connection", async () => {
  const p = await page();
  p.copy();
  await p.finish();
  assert.equal(p.get("to-paste").hidden, false);
  p.server.step = "used";
  await p.poll();
  assert.equal(p.get("used").hidden, false);
  assert.equal(p.get("text").value, "");
  assert.equal(p.get("invited").hidden, true);
  p.server.step = "connected";
  await p.poll();
  assert.equal(p.get("connected").hidden, false);
  assert.equal(p.calls.filter(path => path === "/invite").length, 1);
});

test("manual copy is offered on a plain page only for a current invitation", async () => {
  for (const valid of [true, false]) {
    const p = await page(false);
    if (!valid) p.server.round = "two";
    p.copy();
    await tick();
    assert.equal(p.manual(), 1);
    assert.equal(p.get("invited").hidden, !valid);
    assert.equal(p.get("by-hand").textContent === "manual", valid);
    assert.equal(p.get("to-paste").hidden, true);
  }
});

test("a late copy cannot tell the owner to paste stale text", async () => {
  for (const change of [{ step: "used" }, { step: "over" }, { round: "two" },
    { remaining_ms: 0 }, { error: 403 }, { error: 503 }]) {
    const p = await page();
    p.copy();
    Object.assign(p.server, change);
    await p.finish();
    assert.equal(p.get("invited").hidden, true);
    assert.equal(p.get("to-paste").hidden, true);
    assert.equal(p.get("text").value, "");
    assert.ok(!p.get("used").hidden || !p.get("over").hidden ||
      !p.get("unknown").hidden || p.get("lost").textContent === "lost");
  }
});

test("a clipboard failure after expiry cannot restore text for manual copying", async () => {
  const p = await page();
  p.copy();
  p.expire();
  await p.finish(false);
  assert.equal(p.manual(), 0);
  assert.equal(p.get("unknown").hidden, false);
  assert.equal(p.get("text").value, "");
});

test("a failed check hides the invitation until the same round answers again", async () => {
  const p = await page();
  p.server.error = 503;
  await p.poll();
  assert.equal(p.get("invited").hidden, true);
  assert.equal(p.get("text").value, "");
  p.server.error = null;
  await p.poll();
  assert.equal(p.get("invited").hidden, false);
  p.copy();
  await p.finish(false);
  assert.equal(p.manual(), 0);
  assert.equal(p.get("by-hand").textContent, "manual");
  assert.equal(p.get("to-paste").hidden, true);
  assert.equal(p.calls.filter(path => path === "/invite").length, 1);
});

test("a failed second copy replaces paste instructions with manual copying", async () => {
  const p = await page();
  const label = p.get("copy").textContent;
  p.copy();
  await p.finish();
  assert.equal(p.get("to-paste").hidden, false);
  p.copy();
  await p.finish(false);
  assert.equal(p.get("to-copy").hidden, false);
  assert.equal(p.get("to-paste").hidden, true);
  assert.equal(p.get("then").hidden, true);
  assert.equal(p.get("copy").textContent, label);
  assert.equal(p.get("by-hand").textContent, "manual");
  p.copy();
  await p.finish();
  assert.equal(p.get("to-paste").hidden, false);
  assert.equal(p.get("by-hand").textContent, "");
  assert.equal(p.calls.filter(path => path === "/invite").length, 1);
});

test("a new round during a second copy clears the old invitation", async () => {
  const p = await page();
  p.copy();
  await p.finish();
  p.copy();
  p.server.round = "two";
  await p.finish();
  assert.equal(p.get("unknown").hidden, false);
  assert.equal(p.get("text").value, "");
  assert.equal(p.get("invited").hidden, true);
  assert.equal(p.calls.filter(path => path === "/invite").length, 1);
});

test("duplicate submit and copy cannot restore a used invitation", async () => {
  const p = await page();
  p.get("ask").dispatchEvent(new Event("submit"));
  p.copy();
  p.copy();
  p.server.step = "used";
  await p.finish(false);
  assert.equal(p.get("used").hidden, false);
  assert.equal(p.get("text").value, "");
  assert.equal(p.get("invited").hidden, true);
  assert.equal(p.calls.filter(path => path === "/invite").length, 1);
});

test("losing contact during a retry cannot revive the first paste instruction", async () => {
  const p = await page();
  p.copy();
  await p.finish();
  p.copy();
  p.server.error = 503;
  await p.finish(false);
  assert.equal(p.get("invited").hidden, true);
  p.server.error = null;
  await p.poll();
  assert.equal(p.get("to-copy").hidden, false);
  assert.equal(p.get("to-paste").hidden, true);
  assert.equal(p.get("then").hidden, true);
  assert.equal(p.calls.filter(path => path === "/invite").length, 1);
});

test("an unused invitation ends without showing the copied text again", async () => {
  const p = await page();
  p.copy();
  await p.finish();
  assert.equal(p.get("to-paste").hidden, false);
  p.server.step = "over";
  await p.poll();
  assert.equal(p.get("over").hidden, false);
  assert.equal(p.get("invited").hidden, true);
  assert.equal(p.get("text").value, "");
  assert.equal(p.get("connected").hidden, true);
  assert.equal(p.calls.filter(path => path === "/invite").length, 1);
});
