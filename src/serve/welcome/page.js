"use strict";
const $ = (id) => document.getElementById(id);
// Safari is asked by the owner to open this page, so a key comes with the address. It
// is gone from there before anything else happens. Digits only count when someone types
// them, because any other page could open this one with wrong ones.
let code = location.hash.slice(1);
if (!/^[\w-]{22}$/.test(code)) code = "";
history.replaceState(null, "", location.pathname);
let text = "", step = "waiting", asking = false, pressed = false, copied = false, timer;
// What was typed and asked about, and the question that is on its way.
let tried = "", looking = Promise.resolve();
let round, expires = 0, expiry, revision = 0;
// A hidden page can return to the same entry. Editing or leaving ends it.
let entry = 0;
// The request on the page, and whether its buttons work yet.
let plea = null, ready = false, done, soon;

const digits = () => $("code").value.replace(/\D/g, "");
if (code) $("digits").className = "known";
$("code").required = !code;

const words = () => $("words").dataset;

async function send(path, body = code || digits(), type) {
  const headers = type ? { "Content-Type": type } : {};
  const began = Date.now();
  const response = await fetch(path, { method: "POST", body, headers, cache: "no-store" });
  const said = response.ok ? await response.json() : null;
  // Count time in transit against the remaining lifetime.
  if (said?.remaining_ms) said.until = began + said.remaining_ms;
  return { ok: response.ok, status: response.status, said };
}

function heading() {
  if (step === "invited") return $(copied ? "to-paste" : "to-copy");
  return $(step).querySelector("h1");
}

// `quietly`: nobody pressed anything, so the news is also said.
function show(next, quietly) {
  if (next === step) return;
  if (step === "waiting") clearDigitError();
  step = next;
  for (const id of ["waiting", "invited", "elsewhere", "used", "connected", "unknown", "over"]) $(id).hidden = id !== step;
  $("more").hidden = step !== "waiting" && step !== "invited";
  $("lost").textContent = "";
  if (step !== "invited") forget();
  $("say").textContent = quietly ? heading().textContent : "";
  heading().focus();
}

// Remember only focus lost when hiding this invitation. Never return to the raw text.
let returnFocus = false;
document.addEventListener("focusin", () => { returnFocus = false; });

function resumeAt(target) {
  if (returnFocus) target.focus();
  returnFocus = false;
}

function hideInvitation() {
  if (!$("invited").hidden) returnFocus = $("invited").contains(document.activeElement);
  $("invited").hidden = true;
  $("text").value = "";
  $("by-hand").textContent = "";
  $("say").textContent = "";
}

function lost() {
  if (step === "invited") hideInvitation();
  if (!$("lost").textContent) $("lost").textContent = words().lost;
}

function forget() {
  clearTimeout(expiry);
  expires = 0;
  text = "";
  $("text").value = "";
}

// It comes below the button, so that nothing moves under a finger.
function asked(next) {
  // Old news about one that has its answer.
  if (next && next.id === done) return;
  if ((next && next.id) === (plea && plea.id)) return;
  // Editing the digits also hides a request. Only a checked reply tells us it ended.
  const left = code && plea && !next;
  const had = $("asks").contains(document.activeElement);
  plea = next;
  $("number").textContent = plea ? plea.number : "";
  $("who").textContent = plea ? plea.of.name : "";
  $("whose").textContent = plea ? plea.of.owner : "";
  $("asks").hidden = !plea;
  $("answered").textContent = left ? words().gone : "";
  // Whoever was about to press a button meant the one before.
  clearTimeout(soon);
  works(false);
  if (plea) {
    soon = setTimeout(() => works(true), 1000);
    // Screen readers read it, also when another one takes the place.
    $("asking").blur();
    $("asking").focus({ preventScroll: true });
  } else if (had) heading().focus({ preventScroll: true });
}

function works(now) {
  ready = now;
  for (const id of ["allow", "refuse"]) $(id).setAttribute("aria-disabled", String(!now));
}

async function answer(allows) {
  if (!code || !plea || !ready || pressed) return;
  const { id } = plea;
  pressed = true;
  try {
    const { ok, said } = await send("/answer", JSON.stringify({ code, id, allows }), "application/json");
    if (!ok) throw new Error("refused");
    done = id;
    asked(null);
    $("answered").textContent = said.done ? (allows ? words().allowed : words().refused) : words().gone;
  } catch {
    lost();
  }
  finishRequest();
  later();
}

$("allow").addEventListener("click", () => answer(true));
$("refuse").addEventListener("click", () => answer(false));

function news(said) {
  $("lost").textContent = "";
  if ((round && round !== said.round) || (text && said.step === "waiting")) return show("unknown", true);
  round = said.round;
  if (said.answered) $("not-connected").hidden = false;
  asked(said.asks);
  if (said.step === "invited") {
    if (!text) return show("elsewhere", true);
    if (!(said.until > Date.now())) return show("unknown", true);
    expires = said.until;
    clearTimeout(expiry);
    expiry = setTimeout(() => show("unknown", true), expires - Date.now());
    if (!document.hidden) {
      $("invited").hidden = false;
      $("text").value = text;
      show("invited");
      if (!pressed) resumeAt(heading());
    }
  } else if (said.step !== "waiting") {
    show(said.step, true);
  }
}

function later() {
  clearTimeout(timer);
  if (!["connected", "over", "unknown"].includes(step)) timer = setTimeout(look, 1000);
}

// What it hears while the button works is old, and the button hears more.
function look() {
  if (!asking && !["connected", "over", "unknown"].includes(step)) looking = learn();
}

async function learn() {
  clearTimeout(timer);
  const typed = digits();
  // Wrong digits use up a guess, so nothing asks about them again by itself.
  if (pressed || document.hidden || !code && (typed.length !== 6 || typed === tried)) return;
  if (!code) tried = typed;
  const turn = revision;
  asking = true;
  try {
    const { ok, status, said } = await send("/step", code || typed);
    if (!pressed && turn === revision && step !== "unknown" && (code || typed === digits())) {
      if (ok) {
        code ||= typed;
        news(said);
      } else if (status === 403) refused();
      else throw new Error(status);
    }
  } catch {
    if (turn === revision) {
      if (code) lost();
      else hint(words().retry);
    }
  }
  asking = false;
  // A correction may have arrived while the previous digits were being checked.
  if (!code && turn !== revision) look();
  else later();
}

function hint(message) {
  if ($("wrong").textContent !== message) $("wrong").textContent = message;
}

function finishRequest() {
  pressed = false;
  if (step === "waiting" && $("wrong").textContent === words().busy) hint(words().retry);
}

function clearDigitError() {
  $("wrong").textContent = "";
  $("code").removeAttribute("aria-invalid");
  $("code").removeAttribute("aria-describedby");
}

// The page counts as open from the last digit on, so that a computer can ask.
$("code").addEventListener("input", () => {
  if (step !== "waiting") return;
  // Even retyping the same digits cancels the previous press, never the round.
  revision++;
  entry++;
  // A first check can also be waiting for a connection to come back.
  if (text) {
    forget();
    if (!pressed) return show("unknown", true);
  }
  code = tried = "";
  asked(null);
  clearDigitError();
  look();
});

// After a wrong key in the address, the digits are asked for.
function refused() {
  $("lost").textContent = "";
  if (round || step !== "waiting") return show("unknown", true);
  code = "";
  $("code").value = "";
  $("digits").className = "";
  $("code").required = true;
  invalidDigits(words().wrong);
  $("code").focus();
}

function invalidDigits(message) {
  $("code").setAttribute("aria-invalid", "true");
  $("code").setAttribute("aria-describedby", "wrong");
  $("wrong").textContent = message;
}

$("ask").addEventListener("submit", async (event) => {
  event.preventDefault();
  if (document.hidden || step !== "waiting") return;
  if (pressed || text) {
    if (!code) hint(words().busy);
    return;
  }
  const turn = revision;
  const key = code || digits();
  if (!code && key.length !== 6) {
    invalidDigits(words().incomplete);
    return;
  }
  // A correction can start a second check before the first promise settles.
  if (!code && !asking) {
    clearDigitError();
    tried = "";
    look();
  }
  while (asking && turn === revision) await looking;
  if (turn !== revision || pressed || document.hidden || step !== "waiting") return;
  if (!round || code !== key || $("lost").textContent) {
    if (!$("wrong").textContent) $("wrong").textContent = words().retry;
    return;
  }
  pressed = true;
  revision++;
  const sent = entry;
  clearDigitError();
  const button = event.target.querySelector("button");
  button.setAttribute("aria-disabled", "true");
  try {
    const { ok, status, said } = await send("/invite", key);
    if (ok) {
      if (sent !== entry || round !== said.round) show("unknown", true);
      else if (said.text) {
        text = said.text;
        try {
          await checkInvitation();
        } finally {
          // A dropped check must discard the same invitation as a late reply.
          if (sent !== entry) show("unknown", true);
        }
      } else news(said);
    } else if (status === 403) {
      if (sent === entry) refused();
    } else throw new Error(status);
  } catch {
    if (sent === entry) lost();
    else if (step === "waiting") hint(words().retry);
  }
  button.removeAttribute("aria-disabled");
  finishRequest();
  if (!code && step === "waiting") look();
  else later();
});

// A reply or a clipboard operation can outlive the invitation.
async function checkInvitation() {
  const turn = revision;
  const { ok, status, said } = await send("/step");
  if (turn !== revision || document.hidden) return false;
  if (step === "unknown" || status === 403) return show("unknown", true);
  if (!ok) throw new Error(status);
  news(said);
  return said.step === "invited" && step === "invited" && text && !document.hidden && expires > Date.now();
}

async function put(what) {
  // Browsers only offer this on pages with a certificate that they know.
  if (window.isSecureContext && navigator.clipboard) {
    try {
      await navigator.clipboard.writeText(what);
      return true;
    } catch {
      // Do not select the text after an asynchronous failure. Check it first.
      return false;
    }
  }
  if ($("text").value !== what || document.hidden || Date.now() >= expires) return false;
  $("text").focus();
  $("text").setSelectionRange(0, what.length);
  return document.execCommand("copy");
}

const copyLabel = $("copy").textContent;

function setCopied(success) {
  copied = success;
  $("copy").textContent = success ? words().again : copyLabel;
  $("to-copy").hidden = success;
  $("to-paste").hidden = $("then").hidden = !success;
}

$("copy").addEventListener("click", async () => {
  if (pressed || !text || document.hidden || $("invited").hidden || step !== "invited") return;
  if (Date.now() >= expires) return show("unknown", true);
  pressed = true;
  revision++;
  // A failed or interrupted retry must not restore the last paste instruction.
  setCopied(false);
  $("by-hand").textContent = "";
  try {
    const ok = await put(text);
    if (!text) return;
    hideInvitation();
    if (document.hidden || !await checkInvitation()) return;
    if (ok) setCopied(true);
    else $("by-hand").textContent = words().byHand;
    resumeAt(ok ? heading() : $("copy"));
  } catch {
    lost();
  } finally {
    pressed = false;
    later();
  }
});

// Not in the pictures that iOS keeps of open apps.
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    revision++;
    if (step === "invited") hideInvitation();
  } else look();
});
addEventListener("pagehide", () => {
  revision++;
  entry++;
  forget();
});
look();
