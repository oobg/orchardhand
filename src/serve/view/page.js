// The owner's page. Texts from agents are only ever set as text, never as HTML.

const $ = (id) => document.getElementById(id);
const KEY = "ohand-page";
// An agent often waits a moment between two requests. The line keeps moving.
const PAUSE = 4000;
const MARK = 2500;
const SILENCE = 8000;
const STILL = 3000;

let now = null;
let isOpen = false;
let isOver = false;
let lastWork = -Infinity;
let canPlay = null;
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
  const headers = { Authorization: `Bearer ${sessionStorage.getItem(KEY)}` };
  return fetch(path, { ...options, headers });
}

/** Reads an answer that never ends, and gives up when nothing comes any more. */
async function read(path, signal, take) {
  const stop = new AbortController();
  signal?.addEventListener("abort", () => stop.abort());
  let timer = setTimeout(() => stop.abort(), SILENCE);
  try {
    const answer = await ask(path, { signal: stop.signal });
    if (answer.status === 401) isOver = true;
    if (!answer.ok) return;
    const reader = answer.body.getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return;
      clearTimeout(timer);
      timer = setTimeout(() => stop.abort(), SILENCE);
      take(value);
    }
  } finally {
    clearTimeout(timer);
    stop.abort();
  }
}

// --- What happens ---

async function follow() {
  while (!isOver) {
    let text = "";
    const decoder = new TextDecoder();
    try {
      await read("/live", null, (data) => {
        text += decoder.decode(data, { stream: true });
        const lines = text.split("\n");
        text = lines.pop();
        const last = lines.findLast((line) => line);
        if (last) {
          now = JSON.parse(last);
          const age = now.screen.age_ms;
          seenAt = Number.isFinite(age) ? performance.now() - age : null;
        }
        isOpen = true;
        show();
      });
    } catch {
      // The server is gone or silent. Try again.
    }
    isOpen = false;
    show();
    if (!isOver) await wait(1000);
  }
}

const isTaken = () => now?.control === "owner";

function words() {
  if (isOver) return ["lost", "This page has ended", "Run ohand view to get a new address."];
  if (!isOpen || !now)
    return [
      "lost",
      now ? "Connection to ohand lost" : "Connecting",
      now
        ? "Trying again. The picture is old. To take control now, run ohand take."
        : "",
    ];
  if (!now.control)
    return ["idle", "Agents are blocked", "ohand cannot read its settings, so it refuses everything."];
  if (isTaken()) {
    const detail =
      now.released === null
        ? "Stopping what was running."
        : now.released
          ? "Nothing is held down."
          : now.held
            ? "" // It has a line of its own.
            : "A finger or key may still be held down.";
    return ["owner", "You have control", [detail, ...whatStopped()].filter(Boolean).join(" ")];
  }
  if (now.question) return ["asking", "Waiting for your answer", "The agent goes on once you have decided."];
  const link = now.connected === false ? "ohand cannot reach the iPhone right now." : "";
  if (now.working) lastWork = performance.now();
  if (performance.now() - lastWork < PAUSE) {
    return ["working", `${who(now.working ?? lastWho()) || "An agent"} is using your iPhone`, link];
  }
  return ["idle", "Agents have control", link || "No agent is doing anything right now."];
}

/** What became of the actions that were there when the owner took control. */
function whatStopped() {
  const from = now.events.findLast((event) => event.type === "control.taken")?.seq ?? 0;
  const ended = now.events.filter((event) => event.input !== null && event.began < from && event.seq > from);
  const said = [];
  if (ended.some((event) => event.state === "unknown")) said.push("The action that was running may have arrived.");
  if (ended.some((event) => event.state === "partly_sent")) said.push("Only the first of the running steps were sent.");
  if (ended.some((event) => event.state === "not_sent")) said.push("Waiting actions were cancelled.");
  return said;
}

const lastWho = () => now.events.findLast((event) => event.agent);

/** Any app can choose any name, so the words before it tell it from a command of the owner. */
const who = (what) => (what?.is_command ? "Your command" : what?.agent ? `Agent ${what.agent}` : "");

function show() {
  const [state, title, detail] = words();
  document.body.dataset.state = state;
  setText("title", title);
  setText("detail", detail);
  speak(title, detail);
  showFront();
  const waiting = isOpen && now ? now.waiting : 0;
  $("waiting").hidden = waiting === 0;
  setText("waiting", `${waiting} waiting`);
  // Not `disabled`, which would lose the place of someone who uses the keyboard.
  $("take").ariaDisabled = String(!isOpen || isOver || isTaken());
  $("give").ariaDisabled = String(!isOpen || isOver || !isTaken());
  if (now) {
    showQuestion();
    showEvents();
    showMarks();
    showPicture();
  }
}

const HELD =
  "A finger or key may still be held down on the iPhone. Look at it. Once nothing is pressed, run ohand take --checked in a terminal, and then give control back. If you cannot see the screen, restart the iPhone first.";

// Whether the iPhone was out of reach, and whether it was said that it is back.
let wasCutOff = false;
let saidBack = false;

/** What screen readers say, and the title of the window, which some of them also
 * read when it changes. Only for changes of control, trouble and the connection. */
function speak(title, detail) {
  const isLive = isOpen && !isOver && now;
  const isAgents = isLive && now.control === "agent" && !now.question;
  const control = isAgents ? "Agents have control" : title;
  document.title = `${control} - orchardhand`;
  // Nothing has happened yet while it connects for the first time.
  const said = [control, isAgents ? "" : detail].filter(Boolean).join(". ");
  setText("say-control", now || isOver ? said : "");

  let link = "";
  if (isLive && now.connected === false) {
    link = "ohand cannot reach the iPhone right now.";
    wasCutOff = true;
    saidBack = false;
  } else if (isLive && now.connected && wasCutOff) {
    link = "ohand reaches the iPhone again.";
    saidBack = true;
  } else if (saidBack) {
    wasCutOff = false;
  }
  setText("say-link", link);

  // It stays true when the connection to ohand is lost.
  const held = now?.held ? HELD : "";
  $("held").hidden = !held;
  setText("held", held);
  setText("say-held", held);
  setText("say-picture", isLive && now.has_picture ? HIDDEN[now.hidden] ?? "" : "");
}

const KEYBOARDS = { korean: "Korean keyboard", english: "English keyboard", other: "Another keyboard" };

/** The app in front and what covers it, or nothing when nobody knows. */
function front() {
  const { place, app, covered_by } = now.screen;
  if (place === "home") return "Home Screen";
  if (place === "app_switcher") return "App switcher";
  if (place === "locked") return "Locked";
  if (place !== "app") return "";
  const name = app === "hidden" ? "An app that is not shown here" : now.names[app] ?? app;
  return covered_by === "system" ? `${name}, covered by something of iOS` : name;
}

function age() {
  if (now.screen.sure) return "nothing has changed since";
  if (seenAt === null) return "";
  const seconds = Math.max(0, Math.round((performance.now() - seenAt) / 1000));
  return seconds < 60 ? `${seconds} s ago` : `${Math.floor(seconds / 60)} min ago`;
}

// The app and the cover that screen readers were told last.
let saidFront = "";

/** What agents and commands last saw. Screen readers only hear of another app or cover. */
function showFront() {
  const isKnown = isOpen && !isOver && now?.control === "agent";
  const what = isKnown ? front() : "";
  $("front").hidden = !what;
  setText("front", what && [what, KEYBOARDS[now.screen.keyboard], age()].filter(Boolean).join(", "));
  if (!isKnown) {
    saidFront = "";
    setText("say-front", "");
    return;
  }
  const { place, app, covered_by } = now.screen;
  // After an input nobody knows the cover for a moment. That is no news.
  const isSame = covered_by === "unknown" && saidFront.startsWith(`${place} ${app} `);
  const key = `${place} ${app} ${covered_by}`;
  if (!what || isSame || key === saidFront) return;
  saidFront = key;
  setText("say-front", what);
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
    let ok = false;
    try {
      ok = (await ask(`/${what}`, { method: "POST" })).ok;
    } catch {
      // Said below.
    }
    $("error").hidden = ok;
    setText("error", ok ? "" : `That did not work. Run ohand ${what} in a terminal.`);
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
  const question = isOpen && !isTaken() ? now.question : null;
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
    setText("asker", `Asked by ${question.agent}`);
    $("words").hidden = !question.words;
    $("words").firstElementChild.textContent = `Written by ${question.agent}, not checked`;
    $("words").lastElementChild.textContent = question.words ?? "";
  }
  $("refuse").disabled = left === 0;
  $("allow").disabled = left === 0 || performance.now() < allowFrom;
  setText("left", `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")} left. No answer means no.`);
  if (isNew) $("refuse").focus();
}

async function decide(allow) {
  const id = asked;
  try {
    const answer = await ask("/answer", { method: "POST", body: JSON.stringify({ id, allow }) });
    if (answer.ok) return;
  } catch {
    // Said below.
  }
  $("error").hidden = false;
  setText("error", "Your answer did not arrive, so nothing was allowed.");
}

$("refuse").addEventListener("click", () => decide(false));
$("allow").addEventListener("click", () => decide(true));

const STATES = {
  queued: "Waiting",
  sent: "Sent",
  not_sent: "Not sent",
  partly_sent: "Partly sent",
  unknown: "May have arrived",
};

function describe(event) {
  switch (event.type) {
    case "input.tap": return "Tap";
    case "input.scroll": return "Scroll";
    case "input.swipe": return "Swipe";
    case "input.key": return "Press a key or button";
    case "input.open": return "Open app";
    case "input.text": return `Type ${event.length} ${event.length === 1 ? "character" : "characters"}`;
    case "input.batch": return `${event.steps} ${event.steps === 1 ? "step" : "steps"} at once`;
    case "control.taken": return "You took control";
    case "control.returned": return "You gave control back";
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
  };
  const time = new Date(event.at).toLocaleTimeString("en-GB");
  add("span", describe(event));
  if (event.input === null) {
    item.className = "owner";
    add("small", time);
    return item;
  }
  const state = event.state === "queued" && event.input === running ? "Sending" : STATES[event.state] ?? "";
  add("span", event.times > 1 ? `${state}, ${event.times} times` : state);
  const name = now.names[event.app];
  const app = name ? `${name} (${event.app})` : event.app;
  add("small", [app, who(event)].filter(Boolean).join(", "));
  add("small", time);
  if (["not_sent", "partly_sent", "unknown"].includes(event.state)) {
    item.classList.add("odd");
    if (event.reason) add("small", event.reason === "taken_over" ? "You took control" : event.reason);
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
  protected: "You protect the app that is in front, so it is not shown here.",
  switcher: "The app switcher may be open. It can show protected apps, so it is not shown here. An agent can open an app to leave it.",
  unclear: "ohand cannot tell which app is in front. It could be a protected one, so it is not shown here.",
  not_connected: "ohand connects to the iPhone once you give control back.",
};

function showPicture() {
  const none = isOver
    ? "The page is closed."
    : now.has_picture
      ? HIDDEN[now.hidden] ?? ""
      : "ohand cannot show the screen of a real iPhone yet. Everything else here works.";
  $("nothing").hidden = !none;
  setText("nothing", none);
  $("note").hidden = canPlay !== false || !now.has_picture;
  setText("note", "This browser cannot play the iPhone's video, so the picture changes every 3 seconds. Chrome and Safari play it.");
}

/** Splits a stream into frames: a byte for key frames, four for the length. */
function frames(take) {
  let rest = new Uint8Array();
  return (data) => {
    const all = new Uint8Array(rest.length + data.length);
    all.set(rest);
    all.set(data, rest.length);
    let at = 0;
    while (all.length - at >= 5) {
      const length = new DataView(all.buffer, at + 1).getUint32(0);
      if (all.length - at < 5 + length) break;
      if (length) take(all[at] === 1, all.subarray(at + 5, at + 5 + length));
      at += 5 + length;
    }
    rest = all.slice(at);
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
    return (await VideoDecoder.isConfigSupported({ codec })).supported;
  } catch {
    return false;
  }
}

function draw(frame) {
  const canvas = $("video");
  if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
    canvas.width = frame.displayWidth;
    canvas.height = frame.displayHeight;
  }
  canvas.getContext("2d").drawImage(frame, 0, 0);
  frame.close();
}

async function play(signal) {
  let decoder = null;
  let codec = null;
  let count = 0;
  const stop = new AbortController();
  signal.addEventListener("abort", () => stop.abort());
  try {
    await read("/video", stop.signal, frames((isKey, data) => {
      const wanted = isKey ? codecOf(data) : codec;
      if (isKey && wanted && wanted !== codec) {
        codec = wanted;
        decoder ??= new VideoDecoder({ output: draw, error: () => stop.abort() });
        decoder.configure({ codec, optimizeForLatency: true });
      }
      if (!codec) return;
      // The iPhone's own times are not needed: every frame is shown at once.
      decoder.decode(new EncodedVideoChunk({ type: isKey ? "key" : "delta", timestamp: count++, data }));
    }));
  } finally {
    if (decoder && decoder.state !== "closed") decoder.close();
  }
}

async function showStill() {
  const answer = await ask("/still");
  if (!answer.ok) return;
  const address = URL.createObjectURL(await answer.blob());
  const image = $("still");
  const before = image.src;
  image.src = address;
  image.hidden = false;
  $("video").hidden = true;
  await image.decode().catch(() => {});
  if (before) URL.revokeObjectURL(before);
}

async function watch() {
  canPlay = "VideoDecoder" in self && (await supports("hev1.1.6.L120.B0"));
  while (!isOver) {
    if (document.hidden || !isOpen || !now?.has_picture) {
      await wait(300);
      continue;
    }
    const hidden = new AbortController();
    const check = () => document.hidden && hidden.abort();
    document.addEventListener("visibilitychange", check);
    try {
      await (canPlay ? play(hidden.signal) : showStill());
    } catch {
      // Try again below.
    }
    document.removeEventListener("visibilitychange", check);
    await wait(canPlay ? 500 : STILL);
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
  watch();
}
