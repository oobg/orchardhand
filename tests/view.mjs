// Run with node --test tests/view.mjs. A fake browser and transport run the
// actual page script. Replies can arrive even after the caller cancelled them.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { setImmediate as tick } from "node:timers/promises";
import { runInNewContext } from "node:vm";

const script = await readFile(new URL("../src/serve/view/page.js", import.meta.url), "utf8");
const source = script.replace('import T from "/words.js";', "");
const status = {
  control: "agent", connected: true, has_picture: true, has_stills: true,
  events: [], screen: {}, names: {}, waiting: 0,
};

async function page(video = false) {
  const nodes = new Map();
  const document = new EventTarget();
  document.body = { dataset: {} };
  document.getElementById = (id) => {
    if (!nodes.has(id)) {
      const node = Object.assign(new EventTarget(), {
        children: [], textContent: "", replaceChildren() {},
        hidden: id === "still",
        classList: { toggle(key, value) { this[key] = value; } },
        style: { setProperty(key, value) { this[key] = String(value); } },
        removeAttribute(key) { delete this[key]; },
        focus() { document.activeElement = this; },
        getContext() { return { clearRect() {}, drawImage() { draws++; } }; },
      });
      nodes.set(id, node);
    }
    return nodes.get(id);
  };
  const requests = [];
  const timers = new Set();
  let draws = 0;
  let output;
  class VideoDecoder {
    static async isConfigSupported() { return { supported: true }; }
    constructor(callbacks) { output = callbacks.output; }
    configure() {}
    decode() {}
    close() {}
  }
  const fetch = async (path, { method, signal, headers }) => {
    const request = { path, method, signal, headers };
    requests.push(request);
    if (path === "/still") {
      return { ok: true, blob: () => new Promise((resolve) => { request.finish = resolve; }) };
    }
    const body = new ReadableStream({
      start(stream) {
        request.stream = stream;
        if (path === "/live") stream.enqueue(new TextEncoder().encode(JSON.stringify(status) + "\n"));
      },
    });
    return new Response(body, { headers: method === "POST" ? { "x-ohand-view": "watch" } : {} });
  };
  const context = {
    document, window: new EventTarget(), location: { hash: "" }, sessionStorage: { getItem: () => "owner" },
    T: new Proxy({}, { get: (_, key) => key }), fetch, performance, TextDecoder, URL, AbortController,
    setInterval() {},
    setTimeout(callback, ms) {
      if (ms === 1000) queueMicrotask(callback);
      else timers.add(callback);
      return callback;
    },
    clearTimeout(callback) { timers.delete(callback); },
    ...(video && { VideoDecoder, EncodedVideoChunk: class {} }),
  };
  context.self = context;
  await runInNewContext(`(async () => { ${source} })()`, context);
  await tick();
  const get = document.getElementById;
  assert.deepEqual(requests.map((r) => [r.path, r.method]), [["/live", "GET"]]);
  assert.equal(get("start").disabled, false);
  return {
    get, document, requests, draws: () => draws, deliver: (frame) => output(frame),
    expire() { for (const callback of [...timers]) callback(); },
    async turn(orientation, hidden = null) {
      const live = requests.findLast((r) => r.path === "/live");
      const screen = { place: "app", app: "Notes", orientation };
      live.stream.enqueue(new TextEncoder().encode(JSON.stringify({ ...status, screen, hidden }) + "\n"));
      await tick();
    },
    async start() {
      get("start").dispatchEvent(new Event("click"));
      await tick();
      assert.equal(document.activeElement, get("stop"));
      assert.equal(get("view-state").textContent, "viewing");
      assert.equal(requests.at(-1).headers["x-ohand-view"], "watch");
      return requests.at(-1);
    },
  };
}

test("only a new choice can show a still, even if the last one arrives late", async () => {
  const p = await page();
  const old = await p.start();
  p.get("stop").dispatchEvent(new Event("click"));
  assert.ok(old.signal.aborted);
  assert.equal(p.document.activeElement, p.get("before-title"));
  assert.equal(p.get("view-state").textContent, "off");
  const next = await p.start();
  old.finish(new Blob(["old"]));
  await tick();
  assert.equal(p.get("still").src, undefined);
  next.finish(new Blob(["new"]));
  await tick();
  assert.ok(p.get("still").src);
  p.document.hidden = true;
  p.document.dispatchEvent(new Event("visibilitychange"));
  p.document.hidden = false;
  p.document.dispatchEvent(new Event("visibilitychange"));
  await tick();
  assert.equal(p.get("still").src, undefined);
  assert.equal(p.requests.at(-1).method, "GET");
});

test("a decoder cannot draw after Escape or a lost connection", async () => {
  for (const stop of ["Escape", "video", "live", "silent"]) {
    const p = await page(true);
    const video = await p.start();
    const key = [0, 0, 1, 66, 1, 1, ...Array(12).fill(1)];
    video.stream.enqueue(Uint8Array.of(1, 0, 0, 0, key.length, ...key));
    await tick();
    if (stop === "Escape") p.document.dispatchEvent(Object.assign(new Event("keydown"), { key: "Escape" }));
    else if (stop === "silent") p.expire();
    else p.requests.findLast((r) => r.path === "/" + stop).stream.close();
    await tick();
    let closed = false;
    p.deliver({ close() { closed = true; } });
    assert.ok(closed && video.signal.aborted);
    assert.equal(p.draws(), 0);
    assert.equal(p.get("view-state").textContent, "off");
    assert.equal(p.requests.at(-1).method, "GET");
    assert.equal(p.requests.filter((r) => r.path === "/video").length, 1);
  }
});

test("only a tall video or still needs turning, even when a turn keeps the same dimensions", async () => {
  for (const video of [true, false]) {
    const p = await page(video);
    const request = await p.start();
    const phone = p.get("phone");
    if (video) {
      const key = [0, 0, 1, 66, 1, 1, ...Array(12).fill(1)];
      request.stream.enqueue(Uint8Array.of(1, 0, 0, 0, key.length, ...key));
    } else {
      request.finish(new Blob(["picture"]));
    }
    await tick();
    const frame = (width, height) => {
      if (video) p.deliver({ displayWidth: width, displayHeight: height, close() {} });
      else {
        const image = p.get("still");
        Object.assign(image, { naturalWidth: width, naturalHeight: height });
        image.dispatchEvent(new Event("load"));
      }
    };
    await p.turn("landscape_left");
    frame(600, 1300);
    assert.ok(phone.classList.wide && phone.classList.turned);
    assert.equal(phone.style["--turn"], "90deg");
    await p.turn("landscape_right");
    assert.equal(phone.style["--turn"], "-90deg");
    await p.turn("unknown");
    assert.equal(phone.style["--turn"], "-90deg");
    frame(1300, 600);
    assert.ok(phone.classList.wide && !phone.classList.turned);
    frame(600, 1300);
    await p.turn("unknown", "protected");
    assert.ok(!phone.classList.turned && !p.get("nothing").hidden);
    await p.turn("portrait");
    assert.ok(!phone.classList.wide && !phone.classList.turned);
    p.get("stop").dispatchEvent(new Event("click"));
  }
});
