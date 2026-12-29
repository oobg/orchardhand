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
        ...(id === "video" && { width: 590, height: 1278 }),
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
  const timers = new Map();
  const urls = new Set();
  let withheld = false;
  let time = 0;
  let draws = 0;
  let output;
  class VideoDecoder {
    static async isConfigSupported() {
      if (video === "throws") throw new Error("unsupported codec");
      return { supported: video !== "no HEVC" };
    }
    constructor(callbacks) { output = callbacks.output; }
    configure() {}
    decode() {}
    close() {}
  }
  const fetch = async (path, { method, signal, headers, cache }) => {
    const request = { path, method, signal, headers, cache };
    requests.push(request);
    if (path === "/still") {
      if (withheld) return { ok: false, status: 404 };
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
    T: new Proxy({}, { get: (_, key) => key }), fetch, performance: { now: () => time }, TextDecoder, AbortController,
    URL: {
      createObjectURL(blob) { const url = URL.createObjectURL(blob); urls.add(url); return url; },
      revokeObjectURL(url) { urls.delete(url); URL.revokeObjectURL(url); },
    },
    setInterval() {},
    setTimeout(callback, ms) {
      timers.set(callback, time + ms);
      return callback;
    },
    clearTimeout(callback) { timers.delete(callback); },
    ...(video && { VideoDecoder }),
    ...(video && video !== "no chunks" && { EncodedVideoChunk: class {} }),
  };
  context.self = context;
  await runInNewContext(`(async () => { ${source} })()`, context);
  await tick();
  const get = document.getElementById;
  assert.deepEqual(requests.map((r) => [r.path, r.method]), [["/live", "GET"]]);
  assert.equal(get("start").disabled, false);
  return {
    get, document, requests, urls, draws: () => draws, deliver: (frame) => output(frame),
    withhold(value) { withheld = value; },
    expire() { for (const callback of [...timers.keys()]) callback(); },
    async advance(ms) {
      time += ms;
      for (const [callback, due] of [...timers]) {
        if (due <= time && timers.delete(callback)) callback();
      }
      await tick();
    },
    async turn(orientation, hidden = null, working = null) {
      const live = requests.findLast((r) => r.path === "/live");
      const screen = { place: "app", app: "Notes", orientation };
      live.stream.enqueue(new TextEncoder().encode(JSON.stringify({ ...status, screen, hidden, working }) + "\n"));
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

test("an unsupported browser requests one fresh still at a time after Start", async () => {
  for (const support of [false, "no HEVC", "throws", "no chunks"]) {
    const p = await page(support);
    const first = await p.start();
    assert.equal(first.path, "/still");
    assert.equal(first.cache, "no-store");
    assert.equal(first.headers.Authorization, "Bearer owner");
    assert.equal(p.get("note").hidden, false);
    assert.equal(p.get("take").ariaDisabled, "false");
    await p.advance(2000);
    first.finish(new Blob(["first"]));
    await tick();
    const image = p.get("still");
    const url = image.src;
    assert.ok(url && !image.hidden && p.get("video").hidden);
    await p.advance(999);
    assert.equal(p.requests.at(-1), first);
    await p.advance(1);
    const next = p.requests.at(-1);
    assert.equal(next.path, "/still");
    assert.notEqual(next, first);
    await p.advance(3100);
    assert.equal(p.requests.at(-1), next);
    next.finish(new Blob(["next"]));
    await tick();
    assert.notEqual(image.src, url);
    assert.deepEqual([...p.urls], [image.src]);
    p.get("take").dispatchEvent(new Event("click"));
    assert.equal(p.requests.at(-1).path, "/take");
    assert.equal(p.urls.size, 0);
    assert.ok(!p.requests.some((r) => r.path === "/video"));
  }
});

test("a privacy change erases the still and invalidates even a late reply after reopening", async () => {
  for (const hidden of ["protected", "password", "locked", "switcher", "unclear", "undated"]) {
    const p = await page();
    const first = await p.start();
    first.finish(new Blob(["visible"]));
    await tick();
    assert.equal(p.urls.size, 1);
    await p.advance(3000);
    const late = p.requests.at(-1);
    await p.turn("portrait", hidden);
    assert.equal(p.get("nothing").textContent, hidden);
    assert.equal(p.get("still").ariaHidden, "true");
    assert.equal(p.get("still").src, undefined);
    assert.equal(p.urls.size, 0);
    await p.turn("portrait");
    late.finish(new Blob(["private"]));
    await tick();
    assert.equal(p.urls.size, 0);
    await p.advance(3000);
    p.requests.at(-1).finish(new Blob(["fresh"]));
    await tick();
    assert.equal(p.urls.size, 1);
    assert.equal(p.get("still").ariaHidden, "false");
    p.get("stop").dispatchEvent(new Event("click"));
  }
});

test("a still arriving after 6.5 seconds is discarded even if live status is late", async () => {
  for (const reason of ["locked", "password", null]) {
    const p = await page();
    const late = await p.start();
    await p.advance(5400);
    if (reason) await p.turn("portrait", reason);
    await p.advance(1100);
    late.finish(new Blob(["late"]));
    await tick();
    assert.equal(p.get("still").src, undefined);
    assert.equal(p.urls.size, 0);
    assert.equal(p.get("view-state").textContent, "viewing");
    await p.turn("portrait");
    await p.advance(0);
    const fresh = p.requests.at(-1);
    assert.notEqual(fresh, late);
    fresh.finish(new Blob(["fresh"]));
    await tick();
    assert.equal(p.urls.size, 1);
    p.get("stop").dispatchEvent(new Event("click"));
  }
});

test("a request started with no foreground cannot reveal its reply on unlock", async () => {
  const p = await page();
  const first = await p.start();
  await p.turn("portrait", "unclear");
  first.finish(new Blob(["before"]));
  await tick();
  await p.advance(3000);
  const pending = p.requests.at(-1);
  await p.turn("portrait");
  pending.finish(new Blob(["hidden"]));
  await tick();
  assert.equal(p.urls.size, 0);
  assert.equal(p.get("still").src, undefined);
  p.get("stop").dispatchEvent(new Event("click"));
});

test("while a still waits, the working border, spoken status and Take control stay available", async () => {
  const p = await page("no HEVC");
  const pending = await p.start();
  const working = { agent: "Test", input: 1 };
  await p.turn("portrait", "locked", working);
  assert.equal(p.document.body.dataset.state, "working");
  assert.equal(p.get("title").textContent, "agent_works");
  assert.equal(p.get("nothing").textContent, "locked");
  assert.equal(p.get("say-picture").textContent, "");
  await p.advance(3000);
  await p.turn("portrait", "locked", working);
  assert.equal(p.get("say-picture").textContent, "locked");
  assert.equal(p.document.activeElement, p.get("stop"));
  p.get("take").dispatchEvent(new Event("click"));
  assert.ok(pending.signal.aborted);
  assert.equal(p.requests.at(-1).path, "/take");
  pending.finish(new Blob(["cancelled"]));
  await tick();
  assert.equal(p.urls.size, 0);
});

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

test("a withheld still clears the page and the same view can show the next safe picture", async () => {
  const p = await page();
  const first = await p.start();
  first.finish(new Blob(["visible"]));
  await tick();
  p.withhold(true);
  await p.advance(3000);
  assert.equal(p.get("still").src, undefined);
  assert.equal(p.urls.size, 0);
  await p.turn("portrait");
  p.withhold(false);
  await p.advance(3000);
  const fresh = p.requests.at(-1);
  assert.equal(fresh.path, "/still");
  assert.equal(fresh.signal, first.signal);
  fresh.finish(new Blob(["fresh"]));
  await tick();
  assert.equal(p.urls.size, 1);

  // A brief privacy change still clears that picture and cancels the next.
  await p.advance(3000);
  const live = p.requests.findLast((r) => r.path === "/live");
  const lines = [{ ...status, hidden: "locked" }, status].map((s) => JSON.stringify(s) + "\n").join("");
  live.stream.enqueue(new TextEncoder().encode(lines));
  await tick();
  p.requests.at(-1).finish(new Blob(["late"]));
  await tick();
  assert.equal(p.urls.size, 0);
  assert.equal(p.get("view-state").textContent, "viewing");
  p.get("stop").dispatchEvent(new Event("click"));
});

test("HEVC keeps the screen crop and drops decoder output from before a lock", async () => {
  const p = await page(true);
  const video = await p.start();
  assert.equal(video.path, "/video");
  const key = [0, 0, 1, 66, 1, 1, ...Array(12).fill(1)];
  video.stream.enqueue(Uint8Array.of(2, 0, 0, 0, 8, 0, 0, 2, 88, 0, 0, 5, 20, 1, 0, 0, 0, key.length, ...key));
  await tick();
  const frame = (timestamp) => ({ displayWidth: 608, displayHeight: 1312, timestamp, close() {} });
  p.deliver(frame(0));
  assert.equal(p.get("video").width, 600);
  assert.equal(p.get("video").height, 1300);
  await p.turn("portrait", "locked");
  await p.turn("portrait");
  p.deliver(frame(0));
  assert.equal(p.draws(), 1);
  assert.ok(!p.requests.some((r) => r.path === "/still"));
  p.get("stop").dispatchEvent(new Event("click"));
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
    await p.advance(1000);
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
