"use strict";
const $ = (id) => document.getElementById(id);
// Safari is asked by the owner to open this page, so a key comes with the address. It
// is gone from there before anything else happens. Digits only count when someone types
// them, because any other page could open this one with wrong ones.
let code = location.hash.slice(1);
if (!/^[\w-]{22}$/.test(code)) code = "";
history.replaceState(null, "", location.pathname);
let text = "", step = "waiting", asking = false, pressed = false, copied = false, timer;

const digits = () => $("code").value.replace(/\D/g, "");
if (code) $("digits").className = "known";
$("code").required = !code;

const words = () => $("words").dataset;

async function send(path) {
  const response = await fetch(path, { method: "POST", body: code || digits(), cache: "no-store" });
  return { ok: response.ok, status: response.status, said: response.ok ? await response.json() : null };
}

function heading() {
  if (step === "invited") return $(copied ? "to-paste" : "to-copy");
  return $(step).querySelector("h1");
}

// `quietly`: nobody pressed anything, so the news is also said.
function show(next, quietly) {
  if (next === step) return;
  step = next;
  for (const id of ["waiting", "invited", "elsewhere", "connected", "over"]) $(id).hidden = id !== step;
  $("more").hidden = step === "connected" || step === "over";
  $("lost").textContent = "";
  if (step !== "invited") forget();
  if (quietly) $("say").textContent = heading().textContent;
  heading().focus();
}

function forget() {
  text = "";
  $("text").value = "";
}

function news(said) {
  if (said.step === "invited") {
    if (text) $("text").value = document.hidden ? "" : text;
    else show("elsewhere", true);
  } else if (said.step !== "waiting") {
    show(said.step, true);
  }
}

function later() {
  clearTimeout(timer);
  if (step !== "connected" && step !== "over") timer = setTimeout(look, 1000);
}

// What it hears while the button works is old, and the button hears more.
async function look() {
  clearTimeout(timer);
  if (asking || pressed || document.hidden || !(code || digits().length === 6 && step !== "waiting")) return;
  asking = true;
  try {
    const { ok, status, said } = await send("/step");
    if (!pressed) {
      $("lost").textContent = "";
      if (ok) news(said);
      else if (status === 403) refused();
    }
  } catch {
    $("lost").textContent = words().lost;
  }
  asking = false;
  later();
}

// After a wrong key in the address, the digits are asked for.
function refused() {
  if (step !== "waiting") return show("over", true);
  code = "";
  $("code").value = "";
  $("digits").className = "";
  $("code").required = true;
  $("wrong").textContent = words().wrong;
  $("code").focus();
}

$("ask").addEventListener("submit", async (event) => {
  event.preventDefault();
  if (pressed) return;
  pressed = true;
  $("wrong").textContent = "";
  const button = event.target.querySelector("button");
  button.setAttribute("aria-disabled", "true");
  try {
    const { ok, status, said } = await send("/invite");
    if (ok) {
      code ||= digits();
      if (said.text) {
        text = said.text;
        $("text").value = text;
        show("invited");
      } else news(said);
    } else if (status === 403) refused();
    else throw new Error(status);
  } catch {
    $("lost").textContent = words().lost;
  }
  button.removeAttribute("aria-disabled");
  pressed = false;
  later();
});

async function put(what) {
  // Browsers only offer this on pages with a certificate that they know.
  if (window.isSecureContext && navigator.clipboard) {
    try {
      await navigator.clipboard.writeText(what);
      return true;
    } catch {}
  }
  $("text").focus();
  $("text").setSelectionRange(0, what.length);
  return document.execCommand("copy");
}

$("copy").addEventListener("click", async () => {
  if (!text) return;
  if (!await put(text)) {
    $("by-hand").textContent = words().byHand;
    return;
  }
  copied = true;
  $("by-hand").textContent = "";
  $("copy").textContent = words().again;
  $("to-copy").hidden = true;
  $("to-paste").hidden = $("then").hidden = false;
  heading().focus();
});

// Not in the pictures that iOS keeps of open apps.
document.addEventListener("visibilitychange", () => {
  if (document.hidden) $("text").value = "";
  else look();
});
addEventListener("pagehide", forget);
look();
