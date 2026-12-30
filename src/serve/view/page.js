// The owner's page. Texts from agents are only ever set as text, never as HTML.
// Every word of the page is in words.rs, in each language.

import T from "/words.js";

const $ = (id) => document.getElementById(id);
const KEY = "ohand-page";
// An agent often waits a moment between two requests. The line keeps moving.
const PAUSE = 4000;
const MARK = 2500;
const SILENCE = 8000;
const STILL = 3000;
// The server waits up to five seconds for a safe frame. A slow transfer
// must not extend that window, even if the live status is delayed too.
const STILL_LIMIT = 5000;
// What is over by then is not read out. Someone who only listens would hear each of them.
const SHORT = 3000;
const SHORT_BREAK = 10000;

let now = null;
let isOpen = false;
let isOver = false;
let lastWork = -Infinity;
let canPlay = null;
let current = null;
// When what is known about the screen was seen.
let seenAt = null;

const wait = (ms) => new Promise((done) => setTimeout(done, ms));

async function signIn() {
  const code = location.hash.slice(1);
  if (code) {
    history.replaceState(null, "", "/");
    const answer = await fetch("/open", { method: "POST", body: code });
    if (answer.ok) sessionStorage.setItem(KEY, await answer.text());
  }
  return sessionStorage.getItem(KEY) !== null;
}

function ask(path, options = {}) {
  const headers = { Authorization: `Bearer ${sessionStorage.getItem(KEY)}`, ...options.headers };
  return fetch(path, { ...options, headers });
}

/** A late reply, even from a browser that ignored abort, belongs to its own run. */
async function read(run, path, options, take) {
  const { signal } = run.controller;
  const timeout = () => setTimeout(() => interrupt(run), SILENCE);
  let timer = timeout();
  try {
    const answer = await ask(path, { ...options, signal });
    if (signal.aborted) return;
    if (answer.status === 401) isOver = true;
    if (!answer.ok) return;
    if (path === "/live" && run.view) {
      run.id = answer.headers.get("x-ohand-view");
      if (!run.id) return;
      show();
      watch(run);
    }
    const reader = answer.body.getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done || signal.aborted) return;
      clearTimeout(timer);
      timer = timeout();
      take(value);
    }
  } finally {
    clearTimeout(timer);
  }
}

// --- What happens ---

/** Only the Start button calls this with true. Reconnect for activity and
 * the owner's buttons, even when pictures have stopped. */
async function follow(view = false) {
  current?.controller.abort();
  const run = { view, id: null, controller: new AbortController(), curtain: 0, frames: 0, discardBefore: 0 };
  current = run;
  show();
  let text = "";
  const decoder = new TextDecoder();
  try {
    await read(run, "/live", { method: view ? "POST" : "GET" }, (data) => {
      text += decoder.decode(data, { stream: true });
      const lines = text.split("\n");
      text = lines.pop();
      if (!lines.some(Boolean)) return;
      // A hide and a return can travel in the same chunk. Even then,
      // no pending reply or decoder output may bring the old picture back.
      for (const line of lines) {
        if (!line) continue;
        const wasHidden = now?.hidden;
        now = JSON.parse(line);
        if (!view) continue;
        if (now.connected !== true || now.control !== "agent" || now.hidden === "taken") {
          stopViewing();
          return;
        }
        if (wasHidden || now.hidden) run.discardBefore = run.frames;
        if (Boolean(wasHidden) !== Boolean(now.hidden)) run.curtain++;
        if (now.hidden && !wasHidden) clearPicture();
      }
      const age = now.screen.age_ms;
      seenAt = Number.isFinite(age) ? performance.now() - age : null;
      isOpen = true;
      show();
    });
  } catch {
    // Lost or silent.
  }
  if (current !== run) return;
  isOpen = false;
  run.controller.abort();
  clearPicture();
  current = null;
  show();
  if (!isOver) {
    await wait(1000);
    if (!current) follow();
  }
}

function interrupt(run) {
  if (current !== run) return;
  if (run.view) stopViewing();
  else run.controller.abort();
}

function clearPicture() {
  lastDirection = null;
  const image = $("still");
  if (image.src) URL.revokeObjectURL(image.src);
  image.removeAttribute("src");
  image.hidden = true;
  const canvas = $("video");
  canvas.getContext("2d").clearRect(0, 0, canvas.width, canvas.height);
  canvas.hidden = false;
}

function stopViewing() {
  if (!current?.view) return;
  const focused = document.activeElement === $("stop");
  current.controller.abort();
  clearPicture();
  current = null;
  if (!isOver) follow();
  else show();
  // Holding Enter on Stop must not also start a new view.
  if (focused) $("before-title").focus();
}

$("start").addEventListener("click", () => {
  if ($("start").disabled || document.hidden || current?.view) return;
  follow(true);
  $("stop").focus();
});
$("stop").addEventListener("click", stopViewing);
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") stopViewing();
});
document.addEventListener("visibilitychange", () => {
  if (document.hidden) stopViewing();
});
window.addEventListener("pagehide", stopViewing);

const isTaken = () => now?.control === "owner";

/** Why there is no connection, and what to do. */
const cutOff = () => (now.cause ? `${now.cause.message} ${now.cause.next}` : T.cut_off);

function words() {
  if (isOver) return ["lost", T.ended, T.ended_next];
  if (!isOpen || !now) return ["lost", now ? T.lost : T.connecting, now ? T.lost_next : ""];
  if (!now.control) return ["idle", T.blocked, T.blocked_why];
  if (isTaken()) {
    const detail =
      now.released === null
        ? T.stopping
        : now.released
          ? T.released
          : now.held
            ? "" // It has a line of its own.
            : T.maybe_held;
    return ["owner", T.mine, [detail, ...whatStopped()].filter(Boolean).join(" ")];
  }
  if (current?.id && now.question) return ["asking", T.asking, T.asking_next];
  const link = now.connected === false ? cutOff() : "";
  if (now.working) lastWork = performance.now();
  if (performance.now() - lastWork < PAUSE) return ["working", works(now.working ?? lastWho()), link];
  return ["idle", T.theirs, link || T.nobody_works];
}

/** What became of the actions that were there when the owner took control. */
function whatStopped() {
  const from = now.events.findLast((event) => event.type === "control.taken")?.seq ?? 0;
  const ended = now.events.filter((event) => event.input !== null && event.began < from && event.seq > from);
  const said = [];
  if (ended.some((event) => event.state === "unknown")) said.push(T.may_have_arrived);
  if (ended.some((event) => event.state === "partly_sent")) said.push(T.first_steps);
  if (ended.some((event) => event.state === "not_sent")) said.push(T.cancelled);
  return said;
}

const lastWho = () => now.events.findLast((event) => event.agent);

/** Any app can choose any name, so the words before it tell it from a command of the owner. */
const who = (what) => (what?.is_command ? T.command : what?.agent ? fill(T.agent, { name: what.agent }) : "");

const works = (what) =>
  what?.is_command ? T.command_works : what?.agent ? fill(T.agent_works, { name: what.agent }) : T.somebody_works;

/** Puts values where a text has their names in braces. */
function fill(text, values) {
  return text.replace(/\{(\w+)\}/g, (_, name) => values[name]);
}

function show() {
  const [state, title, detail] = words();
  document.body.dataset.state = state;
  setText("title", title);
  setText("detail", detail);
  speak(title, detail);
  showFront();
  const waiting = isOpen && now ? now.waiting : 0;
  $("waiting").hidden = waiting === 0;
  setText("waiting", fill(T.waiting, { count: waiting }));
  // Not `disabled`, which would lose the place of someone who uses the keyboard.
  $("take").ariaDisabled = String(!isOpen || isOver || isTaken());
  $("give").ariaDisabled = String(!isOpen || isOver || !isTaken());
  if (now) {
    showQuestion();
    showEvents();
    showMarks();
  }
  showPicture();
}

/** What screen readers say, and the title of the window, which some of them also
 * read when it changes. Only for changes of control, trouble and the connection. */
function speak(title, detail) {
  const isLive = isOpen && !isOver && now;
  const isAgents = isLive && now.control === "agent" && !(current?.id && now.question);
  const control = isAgents ? T.theirs : title;
  // What became of everything mostly follows in a moment.
  const isStopping = isLive && isTaken() && now.released === null;
  if (!isStopping) stoppingSince = performance.now();
  const isBrief = isStopping && performance.now() - stoppingSince < SHORT;
  // Nothing has happened yet while it connects for the first time.
  const said = now || isOver ? [control, isAgents || isBrief ? "" : detail].filter(Boolean).join(". ") : "";
  const isDue = say("say-control", said, isLive || isOver || !now ? 0 : SHORT);
  const name = `${control} - orchardhand`;
  if (isDue && document.title !== name) document.title = name;

  // While the owner has control, ohand may not connect at all.
  if (isLive && now.connected === false && !isTaken()) say("say-link", cutOff(), SHORT_BREAK);
  else if (isLive) say("say-link", now.connected && $("say-link").textContent ? T.back : "");

  // It stays true when the connection to ohand is lost.
  const held = now?.held ? T.held : "";
  $("held").hidden = !held;
  setText("held", held);
  say("say-held", held);
  // Nobody asked for the picture while agents only pass through an app. Its return is only
  // news for whoever heard that it was gone.
  const shows = isAgents && current?.id && now.has_picture;
  const back = $("say-picture").textContent && !now?.is_late ? T.picture_back : "";
  say("say-picture", shows ? HIDDEN[now.hidden] ?? back : "", shows ? SHORT : 0);
}

const coming = new Map();
let stoppingSince = 0;

/** Says it once it has stayed the same for so many milliseconds, and tells whether it has. */
function say(id, text, after = 0) {
  if (coming.get(id)?.text !== text) coming.set(id, { text, since: performance.now() });
  const isDue = performance.now() - coming.get(id).since >= after;
  if (isDue) setText(id, text);
  return isDue;
}

const KEYBOARDS = { korean: T.korean_keys, english: T.english_keys, other: T.other_keys };
const COVERS = {
  control_center: T.control_center,
  notification_center: T.notification_center,
  alert: T.system_alert,
  siri: T.siri,
};

/** The app in front and what covers it, or nothing when nobody knows. */
function front() {
  const { place, app, covered_by } = now.screen;
  if (place === "app_switcher") return T.front_switcher;
  if (place === "locked") return T.front_locked;
  const cover = COVERS[covered_by];
  if (place !== "app" && place !== "home") return cover ?? "";
  const name = place === "home" ? T.front_home : app === "hidden" ? T.front_hidden : now.names[app] ?? app;
  if (cover) return fill(T.covered_by, { name, cover });
  return covered_by === "system" ? fill(T.covered, { name }) : name;
}

function age() {
  if (now.screen.sure) return T.no_change;
  if (seenAt === null) return "";
  const seconds = Math.max(0, Math.round((performance.now() - seenAt) / 1000));
  return seconds < 60
    ? fill(T.seconds_ago, { count: seconds })
    : fill(T.minutes_ago, { count: Math.floor(seconds / 60) });
}

// The app and what covers it, as somebody saw it last.
let lastFront = null;

/** What agents and commands last saw. Screen readers only hear of another app or cover. */
function showFront() {
  const isKnown = isOpen && !isOver && now?.control === "agent";
  const what = isKnown ? front() : "";
  $("front").hidden = !what;
  setText("front", what && [what, KEYBOARDS[now.screen.keyboard], age()].filter(Boolean).join(", "));
  if (!isKnown) {
    lastFront = null;
  } else if (what) {
    const { place, app, covered_by } = now.screen;
    // After an input nobody knows the cover for a moment. That is no news.
    const isSame = covered_by === "unknown" && lastFront?.place === place && lastFront.app === app;
    if (!isSame) lastFront = { place, app, what };
  }
  say("say-front", lastFront?.what ?? "", lastFront ? SHORT : 0);
}
setInterval(showFront, 1000);

/** Without touching what has not changed, so that it is not read out again. */
function setText(id, text) {
  if ($(id).textContent !== text) $(id).textContent = text;
}

/** Each button only ever does what it says, whatever has changed meanwhile. */
for (const what of ["take", "give"]) {
  $(what).addEventListener("click", async () => {
    if ($(what).ariaDisabled === "true") return;
    if (what === "take") stopViewing();
    // Emptied first, so that the same words are read again.
    setText("error", "");
    let ok = false;
    try {
      ok = (await ask(`/${what}`, { method: "POST" })).ok;
    } catch {
      // Said below.
    }
    $("error").hidden = ok;
    setText("error", ok ? "" : what === "take" ? T.take_failed : T.give_failed);
  });
}

// --- A question to the owner ---
//
// The server does not ask anything yet. While it does, no input may go out. A
// question has an `id`, the `app`, the
// `item` and the values `from` and `to` that ohand read itself, the `agent`, its
// own `words`, and the time `until` which it can be answered.

let asked = null;
let allowFrom = 0;

function showQuestion() {
  const question = isOpen && current?.id && !isTaken() ? now.question : null;
  $("question").hidden = !question;
  if (!question) {
    asked = null;
    return;
  }
  const left = Math.max(0, Math.ceil((Date.parse(question.until) - Date.now()) / 1000));
  const isNew = asked !== question.id;
  if (isNew) {
    asked = question.id;
    // A click meant for something else must not allow it.
    allowFrom = performance.now() + 1000;
    setText("item", `${question.app}, ${question.item}`);
    setText("from", question.from);
    setText("to", question.to);
    setText("say-change", fill(T.change, question));
    setText("asker", fill(T.asked_by, { name: question.agent }));
    $("words").hidden = !question.words;
    $("words").firstElementChild.textContent = fill(T.written_by, { name: question.agent });
    $("words").lastElementChild.textContent = question.words ?? "";
  }
  $("refuse").disabled = left === 0;
  $("allow").disabled = left === 0 || performance.now() < allowFrom;
  setText("left", fill(T.left, { time: `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}` }));
  if (isNew) $("refuse").focus();
}

async function decide(allow) {
  const id = asked;
  const run = current;
  if (!id || !run?.id) return;
  try {
    const answer = await ask("/answer", {
      method: "POST", signal: run.controller.signal, body: JSON.stringify({ id, allow }),
    });
    if (answer.ok) return;
  } catch {
    // Said below.
  }
  if (run.controller.signal.aborted) return;
  $("error").hidden = false;
  setText("error", T.not_answered);
}

$("refuse").addEventListener("click", () => decide(false));
$("allow").addEventListener("click", () => decide(true));

const STATES = {
  queued: T.queued,
  sent: T.sent,
  not_sent: T.not_sent,
  partly_sent: T.partly_sent,
  unknown: T.unknown,
};

const PLACES = [
  [T.top_left, T.top, T.top_right],
  [T.at_left, T.middle, T.at_right],
  [T.bottom_left, T.bottom, T.bottom_right],
];

/** Where the mark on the picture is, for whoever does not see it. */
function place({ x, y }) {
  const third = (part) => Math.min(2, Math.max(0, Math.floor(part * 3)));
  return PLACES[third(y)][third(x)];
}

function describe(event) {
  switch (event.type) {
    case "input.tap": return event.point ? `${T.tap}, ${place(event.point)}` : T.tap;
    case "input.scroll": return T.scroll;
    case "input.swipe": return T.swipe;
    case "input.key": return T.key;
    case "input.open": return T.open;
    case "input.text": return event.length === 1 ? T.letter : fill(T.letters, { count: event.length });
    case "input.batch": return event.steps === 1 ? T.step : fill(T.steps, { count: event.steps });
    case "control.taken": return T.took;
    case "control.returned": return T.gave;
    default: return null;
  }
}

let shownEvents = 0;

function showEvents() {
  const newest = now.events.at(-1)?.seq ?? 0;
  const running = now.working?.input;
  const key = `${newest} ${running} ${Object.keys(now.names).length}`;
  if (key === shownEvents) return;
  shownEvents = key;
  const rows = new Map();
  for (const event of now.events) {
    if (!describe(event)) continue;
    // One row for each input, with what was heard of it last.
    rows.set(event.input ?? `control ${event.seq}`, event);
  }
  const all = [...rows.values()].sort((a, b) => a.seq - b.seq);
  const isOpen = (event) => event.state === "queued";
  // The one that is running, and then the others in their order.
  const open = all.filter(isOpen).sort((a, b) => (b.input === running) - (a.input === running));
  const latest = (events, most) => events.filter((event) => !isOpen(event)).slice(-most).reverse();
  // Apart, so that refused requests cannot push out what was carried out.
  const ended = latest(all.filter((event) => event.state !== "not_sent"), 8);
  const refused = latest(all.filter((event) => event.state === "not_sent"), 4);
  $("now").hidden = open.length === 0;
  $("running").replaceChildren(...open.map((event) => row(event, running)));
  $("empty").hidden = ended.length > 0;
  $("events").replaceChildren(...ended.map((event) => row(event, running)));
  $("not-sent").hidden = refused.length === 0;
  $("refused").replaceChildren(...refused.map((event) => row(event, running)));
}

function row(event, running) {
  const item = document.createElement("li");
  const add = (tag, text) => {
    const part = document.createElement(tag);
    part.textContent = text;
    item.append(part);
    return part;
  };
  const time = new Date(event.at).toLocaleTimeString("en-GB");
  add("span", describe(event));
  if (event.input === null) {
    item.className = "owner";
    add("small", time);
    return item;
  }
  const state = event.state === "queued" && event.input === running ? T.sending : STATES[event.state] ?? "";
  add("span", event.times > 1 ? fill(T.times, { state, count: event.times }) : state);
  const name = now.names[event.app];
  const app = name ? `${name} (${event.app})` : event.app;
  add("small", [app, who(event)].filter(Boolean).join(", "));
  add("small", time);
  if (["not_sent", "partly_sent", "unknown"].includes(event.state)) {
    item.classList.add("odd");
    if (event.reason) {
      const why = add("small", event.reason === "taken_over" ? T.took : event.reason);
      // A few reasons are only in English, and need an English voice.
      if (!/[가-힣]/.test(why.textContent)) why.lang = "en";
    }
  }
  return item;
}

function showMarks() {
  const latest = new Map();
  for (const event of now.events) if (event.point) latest.set(event.input, event);
  const wanted = new Map();
  for (const [input, event] of latest) {
    const isSending = event.state === "queued" && input === now.working?.input;
    const hasLanded = ["sent", "unknown"].includes(event.state) && Date.now() - Date.parse(event.at) < MARK;
    // Once the owner has control, a mark would look like a finger still down.
    if (isOpen && !isTaken() && (isSending || hasLanded)) wanted.set(String(input), [event.point, isSending]);
  }
  for (const mark of [...$("marks").children]) if (!wanted.has(mark.dataset.input)) mark.remove();
  for (const [input, [point, isSending]] of wanted) {
    let mark = [...$("marks").children].find((m) => m.dataset.input === input);
    if (!mark) {
      mark = document.createElement("i");
      mark.dataset.input = input;
      mark.style.left = `${point.x * 100}%`;
      mark.style.top = `${point.y * 100}%`;
      $("marks").append(mark);
    }
    mark.classList.toggle("sending", isSending);
  }
}

// --- The picture ---

const HIDDEN = {
  locked: T.locked,
  password: T.password,
  protected: T.protected,
  undated: T.undated,
  switcher: T.switcher,
  unclear: T.unclear,
  ios_asks: T.ios_asks,
  taken: T.taken,
  not_connected: T.not_connected,
};

function showPicture() {
  const viewing = Boolean(current?.view);
  $("stop").hidden = $("phone").hidden = !viewing;
  $("before").hidden = viewing;
  setText("view-state", !viewing ? T.off : current.id ? T.viewing : T.starting);
  const supported = now?.has_picture && canPlay !== null && (canPlay || now.has_stills);
  $("start").disabled = viewing || !isOpen || isOver || !supported || now.connected !== true || now.control !== "agent";
  const why = isOver ? T.closed : isTaken() ? T.taken : now && canPlay !== null && !supported ? T.no_picture : "";
  setText("unavailable", why);
  if (!viewing) {
    $("late").hidden = $("note").hidden = true;
    return;
  }
  orientPicture();
  const none = HIDDEN[now.hidden] ?? "";
  $("nothing").hidden = !none;
  setText("nothing", none);
  // Only the reason for hiding the picture should be read out.
  $("video").ariaHidden = $("still").ariaHidden = String(Boolean(none));
  $("late").hidden = isOver || !now.is_late;
  $("note").hidden = canPlay !== false || !now.has_stills;
  setText("note", T.stills);
}

/** Splits a stream into frames: a byte for key frames, four for the length. */
function frames(take) {
  const header = new Uint8Array(5);
  const view = new DataView(header.buffer);
  let used = 0, body = null;
  return (data) => {
    let at = 0;
    while (at < data.length) {
      const part = body || header;
      const n = Math.min(part.length - used, data.length - at);
      part.set(data.subarray(at, at + n), used);
      used += n;
      at += n;
      if (used < part.length) return;
      used = 0;
      if (body) {
        body = null;
        take(header[0], part);
      } else {
        const length = view.getUint32(1);
        if (length > 64 * 1024 * 1024) throw new RangeError("video frame too large");
        if (length) body = new Uint8Array(length);
      }
    }
  };
}

/** The codec string (ISO 14496-15, annex E) from the parameter set of a key frame. */
function codecOf(data) {
  for (let i = 0; i + 4 < data.length; i++) {
    if (data[i] || data[i + 1] || data[i + 2] !== 1 || ((data[i + 3] >> 1) & 63) !== 33) continue;
    const bytes = [];
    for (let k = i + 6, zeros = 0; bytes.length < 12 && k < data.length; k++) {
      if (zeros >= 2 && data[k] === 3) {
        zeros = 0; // only there so that no start code appears by accident
        continue;
      }
      zeros = data[k] ? 0 : zeros + 1;
      bytes.push(data[k]);
    }
    if (bytes.length < 12) return null;
    const space = ["", "A", "B", "C"][bytes[0] >> 6];
    let fits = 0;
    for (let bit = 0; bit < 32; bit++) if (bytes[1 + (bit >> 3)] & (128 >> (bit & 7))) fits += 2 ** bit;
    const limits = bytes.slice(5, 11);
    while (limits.length && !limits.at(-1)) limits.pop();
    const hex = (n) => n.toString(16).toUpperCase();
    const tier = bytes[0] & 32 ? "H" : "L";
    return ["hev1", space + (bytes[0] & 31), hex(fits), tier + bytes[11], ...limits.map(hex)].join(".");
  }
  return null;
}

async function supports(codec) {
  try {
    return (await VideoDecoder.isConfigSupported({ codec })).supported === true;
  } catch {
    return false;
  }
}

/** A frame can have a little more than the screen at its right and lower edges. */
const EDGE = 64;

/** How much of a frame is the screen. All of it when the size of the screen is not known or
    does not fit, for example when only one of the two is turned. */
function shown(frame, screen) {
  const all = [frame.displayWidth, frame.displayHeight];
  const fits = screen && all.every((n, i) => n >= screen[i] && n - screen[i] < EDGE);
  return fits ? screen : all;
}

// Right after input, the direction can be unknown for a moment. Keep the
// last display angle only while looking at the same visible app.
let lastDirection = null;

// The stream can already be wide. Rotate just the cropped image, leaving
// the marks and the privacy curtain in the displayed coordinate system.
function orientPicture() {
  const phone = $("phone");
  const still = $("still");
  const video = $("video");
  const [w, h] = still.hidden ? [video.width, video.height] : [still.naturalWidth, still.naturalHeight];
  const { app, place, orientation } = now?.screen ?? {};
  if (now?.hidden || app === "hidden" || !current?.view) lastDirection = null;
  else if (orientation && orientation !== "unknown") lastDirection = { app, place, orientation };
  else if (lastDirection?.app !== app || lastDirection?.place !== place) lastDirection = null;
  if (!w || !h) return;
  const way = lastDirection?.orientation;
  const angle = way === "landscape_left" ? 90 : way === "landscape_right" ? -90 : 0;
  const turn = w < h ? angle : 0;
  phone.classList.toggle("wide", w > h || turn !== 0);
  phone.classList.toggle("turned", turn !== 0);
  phone.style.setProperty("--turn", turn + "deg");
  phone.style.setProperty("--aspect", Math.max(w, h) / Math.min(w, h));
}

$("still").addEventListener("load", orientPicture);

function draw(frame, screen) {
  const canvas = $("video");
  const [width, height] = shown(frame, screen);
  if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width;
    canvas.height = height;
    orientPicture();
  }
  canvas.getContext("2d").drawImage(frame, 0, 0);
  frame.close();
}

async function play(run, headers) {
  let decoder = null;
  let codec = null;
  let screen = null;
  const { signal } = run.controller;
  try {
    await read(run, "/video", { headers }, frames((kind, data) => {
      if (kind === 2) {
        const size = new DataView(data.buffer, data.byteOffset);
        screen = [size.getUint32(0), size.getUint32(4)];
        return;
      }
      const isKey = kind === 1;
      const wanted = isKey ? codecOf(data) : codec;
      if (isKey && wanted && wanted !== codec) {
        codec = wanted;
        decoder ??= new VideoDecoder({
          output: (frame) => {
            if (signal.aborted || now.hidden || frame.timestamp < run.discardBefore) frame.close();
            else draw(frame, screen);
          },
          error: () => interrupt(run),
        });
        decoder.configure({ codec, optimizeForLatency: true });
      }
      if (!codec) return;
      // The iPhone's own times are not needed: every frame is shown at once.
      decoder.decode(new EncodedVideoChunk({ type: isKey ? "key" : "delta", timestamp: run.frames++, data }));
    }));
  } finally {
    if (decoder && decoder.state !== "closed") decoder.close();
  }
}

async function watch(run) {
  const headers = { "x-ohand-view": run.id };
  const { signal } = run.controller;
  try {
    if (canPlay) {
      await play(run, headers);
      return;
    }
    while (!signal.aborted) {
      const began = performance.now();
      const curtain = run.curtain;
      const timer = setTimeout(() => interrupt(run), SILENCE);
      try {
        const answer = await ask("/still", { headers, signal, cache: "no-store" });
        if (signal.aborted) return;
        if (answer.status === 401) isOver = true;
        // A protected app or login can keep a still back.
        if (!answer.ok && answer.status !== 404) return;
        if (answer.status === 404) clearPicture();
        else {
          const blob = await answer.blob();
          if (signal.aborted) return;
          if (performance.now() - began >= STILL_LIMIT) clearPicture();
          else if (!now.hidden && curtain === run.curtain) {
            const image = $("still");
            if (image.src) URL.revokeObjectURL(image.src);
            image.src = URL.createObjectURL(blob);
            image.hidden = false;
            $("video").hidden = true;
          }
        }
      } finally {
        clearTimeout(timer);
      }
      // One request at a time. The privacy delay counts towards the interval.
      await wait(Math.max(0, STILL - (performance.now() - began)));
    }
  } catch {
    // No automatic retry of a lost picture.
  } finally {
    if (current === run) stopViewing();
  }
}

try {
  isOver = !(await signIn());
} catch {
  isOver = true;
}
show();
if (!isOver) {
  // Marks and the line also change while nothing new comes.
  setInterval(show, 250);
  follow();
  canPlay = typeof VideoDecoder === "function" && typeof EncodedVideoChunk === "function"
    && await supports("hev1.1.6.L120.B0");
  show();
}
