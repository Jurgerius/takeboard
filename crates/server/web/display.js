// TakeBoard display for iPads and other browsers in the network. Read-only: the page only
// listens. The app sends the state (JSON) on every change and a heartbeat (the agent's tick
// time in ms) at least every 100 ms; heartbeats come only while the agent runs.
//
// Rule 1: only a heartbeat proves the state is current. A state message alone does not (a
// new page gets the last state at once, even when the agent stopped long ago). Without a
// heartbeat for 300 ms the display dims with no number, REC or text; after 2 s it says
// "Connection lost". The last known state is never kept on screen.

const STALE_AFTER_MS = 300;
const TEXT_AFTER_MS = 2000;
const RECONNECT_MS = 500;

const numberOnly = new URLSearchParams(location.search).get("mode") === "number";
document.body.classList.toggle("number-only", numberOnly);

let state = null;
// Unverified from the start: dimmed at once, "Connection lost" only if no heartbeat comes.
let lastAlive = performance.now() - STALE_AFTER_MS - 1;

// A heartbeat carries the agent's tick time (app clock, ms). Its arrival minus that stamp is
// the transfer time plus the offset between the clocks; the smallest one seen is the
// baseline. A heartbeat that arrives later than the baseline by more than STALE_AFTER_MS
// was held up on the way (network, a stuck window) and proves nothing about the state now.
// The baseline may creep up by 0.1 ms per second so clocks drifting apart are no problem.
let base = Infinity;
let baseAt = 0;
function heartbeat(stamp) {
  const now = performance.now();
  const d = now - stamp;
  if (base !== Infinity) base += (now - baseAt) * 1e-4;
  baseAt = now;
  if (d < base) base = d;
  const late = d - base;
  if (late <= STALE_AFTER_MS) lastAlive = Math.max(lastAlive, now - late);
}
function resetHeartbeat() {
  base = Infinity;
}
let shown = "";

const el = (id) => document.getElementById(id);
function set(id, text) {
  const e = el(id);
  if (e.textContent !== text) e.textContent = text;
}

function connect() {
  const ws = new WebSocket(`ws://${location.host}/ws`);
  // A new connection may be a restarted app with a new clock.
  ws.onopen = resetHeartbeat;
  ws.onmessage = (e) => {
    if (/^\d+$/.test(e.data)) {
      heartbeat(Number(e.data));
    } else {
      try { state = JSON.parse(e.data); } catch { state = null; }
      renderTakes();
    }
    render();
  };
  ws.onclose = () => {
    state = null;
    renderTakes();
    setTimeout(connect, RECONNECT_MS);
  };
  ws.onerror = () => ws.close();
}

function elapsed(since) {
  if (!since) return "";
  const s = Math.max(0, Math.floor((Date.now() - since) / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function file(n) {
  return n != null ? ` · file ${n}` : "";
}

function labelText(l) {
  return [l.work, l.movement, l.bars].filter((x) => x && x.trim()).join(" · ");
}

// Called on every message and by the watchdog. Touches the DOM only when something differs.
function render() {
  const age = performance.now() - lastAlive;
  const fresh = state && age <= STALE_AFTER_MS;
  const d = fresh ? state.display : null;
  const ok = !!d && d.status === "ok";
  const played = ok && !d.rec && state.playing && state.cursor ? state.cursor : null;
  const body = document.body.classList;
  body.toggle("dimmed", !ok);
  body.toggle("rec", ok && d.rec);
  body.toggle("playing", !!played);

  let message = "";
  if (age > TEXT_AFTER_MS) message = "Connection lost";
  else if (d && d.status === "message") message = d.message;
  set("message", message);

  if (!ok) {
    set("number", "");
    set("sub", "");
    set("label", "");
    set("warnings", "");
  } else {
    const take = played ? played.take : d.take;
    set("number", take != null ? String(take) : "–");
    el("number").classList.toggle("provisional", !played && d.provisional);
    if (played) set("sub", `Playing${file(played.file_take)}`);
    else if (d.rec) set("sub", `REC ${elapsed(d.rec_since)}${d.provisional ? " · provisional" : ""}${file(d.file_take)}`);
    else set("sub", d.next != null ? `Next: ${d.next}${file(d.file_next)}` : "");
    set("label", played ? played.label : labelText(state.label));
    const warn = d.warnings.slice();
    if (d.fallback) warn.push("number from other tracks");
    set("warnings", warn.join(" · "));
  }

  set("session", state && state.session ? state.session : "");
}

// The recent takes are history, not live state: they stay (greyed) while dimmed. Redrawn
// only when they change.
function renderTakes() {
  const key = state ? JSON.stringify(state.takes) : "";
  if (key === shown) return;
  shown = key;
  const rows = (state ? state.takes : []).map((t) => {
    const tr = document.createElement("tr");
    const num = document.createElement("td");
    num.className = "num";
    num.textContent = t.take != null ? t.take : "–";
    if (t.file_take != null) {
      const f = document.createElement("span");
      f.className = "file";
      f.textContent = `file ${t.file_take}`;
      num.append(f);
    }
    const cells = [
      [t.duration != null ? `${t.duration.toFixed(1)} s` : "", "len"],
      [t.work, "text"],
      [t.movement, "text"],
      [t.bars, ""],
      [t.notes.join(" · "), "notes"],
    ];
    tr.append(num, ...cells.map(([text, cls]) => {
      const td = document.createElement("td");
      if (cls) td.className = cls;
      td.textContent = text;
      return td;
    }));
    return tr;
  });
  el("takes").replaceChildren(...rows);
}

// The screen must not sleep. Screen Wake Lock may need a secure context (https); over plain
// http in the local network it may be missing, then the page shows how to set Auto-Lock.
let lock = null;
async function keepAwake() {
  if (!("wakeLock" in navigator)) {
    el("hint").hidden = false;
    return;
  }
  try {
    lock = await navigator.wakeLock.request("screen");
    lock.addEventListener("release", () => { lock = null; });
    el("hint").hidden = true;
  } catch {
    el("hint").hidden = false;
  }
}
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible" && !lock) keepAwake();
});
document.addEventListener("click", () => { if (!lock) keepAwake(); });

keepAwake();
connect();
// Watchdog (dims without new messages) and the running REC time.
setInterval(render, 100);
