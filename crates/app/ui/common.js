// Shared helpers for both windows. The Tauri API is exposed as window.__TAURI__.

const tauri = window.__TAURI__;

function invoke(cmd, args) {
  return tauri.core.invoke(cmd, args || {});
}

// Rule 1: the agent sends a heartbeat on every display tick (50 ms). When it stops (agent
// or event delivery stuck), the last state is never kept: after 300 ms the windows dim with
// no number, REC or text, after 2 s they say "Connection lost".
const STALE_AFTER_MS = 300;
const TEXT_AFTER_MS = 2000;
// A new or reloaded window starts unverified: `get_state` returns the last state even when
// the agent stopped, so only a heartbeat makes it current (dimmed at once, no text).
let lastAlive = performance.now() - STALE_AFTER_MS - 1;

// A heartbeat carries the agent's tick time (app clock, ms). Its arrival minus that stamp is
// the transfer time plus the offset between the clocks; the smallest one seen is the
// baseline. A heartbeat that arrives later than the baseline by more than STALE_AFTER_MS
// was held up on the way (a stuck window) and proves nothing about the state now.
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
tauri.event.listen("alive", (e) => heartbeat(e.payload));

function unverified(state, text) {
  return {
    ...state,
    playing: false,
    cursor: null,
    display: {
      status: text ? "message" : "dimmed",
      message: text ? "Connection lost" : null,
      rec: false, take: null, provisional: false, fallback: false, next: null,
      rec_since: null, take_started: null, warnings: [], file_take: null, file_next: null,
    },
  };
}

// Calls `render(state)` now and on every state change from the app, and dims the window
// while the agent's heartbeat is missing.
function subscribe(render) {
  let latest = null;
  let shown = "ok";
  const show = () => {
    if (!latest) return;
    const age = performance.now() - lastAlive;
    shown = age > TEXT_AFTER_MS ? "text" : age > STALE_AFTER_MS ? "dimmed" : "ok";
    render(shown === "ok" ? latest : unverified(latest, shown === "text"));
  };
  tauri.event.listen("state", (e) => { latest = e.payload; show(); });
  invoke("get_state").then((s) => { latest = s; show(); });
  setInterval(() => {
    const age = performance.now() - lastAlive;
    const now = age > TEXT_AFTER_MS ? "text" : age > STALE_AFTER_MS ? "dimmed" : "ok";
    if (now !== shown) show();
  }, 100);
}

function elapsed(since) {
  if (!since) return "";
  const s = Math.max(0, Math.floor((Date.now() - since) / 1000));
  const m = Math.floor(s / 60);
  return `${m}:${String(s % 60).padStart(2, "0")}`;
}

function labelText(label) {
  return [label.work, label.movement, label.bars].filter((x) => x && x.trim()).join(" · ");
}
