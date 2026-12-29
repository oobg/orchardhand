"use strict";
const button = document.getElementById("copy");
const message = document.getElementById("status");
const say = (what) => { message.textContent = message.dataset[what]; };
let key = "", ended = false;

function finish(what) {
  ended = true;
  key = "";
  button.setAttribute("aria-disabled", "true");
  say(what);
}

async function send(path, body) {
  const response = await fetch(path, {
    method: "POST", body, cache: "no-store", credentials: "omit", redirect: "error",
    mode: "same-origin", signal: AbortSignal.timeout(10000)
  });
  if (!response.ok) throw new Error();
  return response.text();
}

async function prepare() {
  const code = location.hash.slice(1);
  history.replaceState(null, "", location.pathname);
  if (!/^[\w-]{43}$/.test(code)) return finish("failed");
  const value = await send("/ask-setup/prepare", code);
  if (ended || !/^[\w-]{43}$/.test(value)) return finish("failed");
  key = value;
  button.removeAttribute("aria-disabled");
  say("ready");
}

// This page uses HTTP over Tailscale. Supply the clipboard data directly in
// the tap, without putting a key in the document or moving VoiceOver focus.
function copy(address) {
  let written = false;
  const put = (event) => {
    event.preventDefault();
    event.clipboardData.setData("text/plain", address);
    written = true;
  };
  // Some browsers require a selection even when the event supplies the data.
  const selection = document.getSelection();
  document.addEventListener("copy", put);
  try {
    selection.selectAllChildren(button);
    return document.execCommand("copy") && written;
  } finally {
    document.removeEventListener("copy", put);
    selection.removeAllRanges();
  }
}

button.addEventListener("click", async () => {
  if (!key || document.hidden || ended) return;
  const value = key;
  key = "";
  button.setAttribute("aria-disabled", "true");
  say("working");
  try {
    const address = location.origin + "/ask/" + value;
    if (window.isSecureContext && navigator.clipboard) {
      await navigator.clipboard.writeText(address);
    } else if (!copy(address)) throw new Error();
  } catch {
    if (!ended) {
      key = value;
      button.removeAttribute("aria-disabled");
      say("retry");
    }
    return;
  }
  if (ended || document.hidden) return finish("failed");
  try {
    await send("/ask-setup/enable", value);
    if (!ended) finish("done");
  } catch {
    finish("failed");
  }
});

function leave() {
  if (!ended) finish("failed");
}
addEventListener("pagehide", leave);
// Safari may reuse this tab when the owner starts over with another fragment.
addEventListener("hashchange", () => { leave(); location.reload(); });
document.addEventListener("visibilitychange", () => { if (document.hidden) leave(); });
setTimeout(leave, 120000);
prepare().catch(leave);
