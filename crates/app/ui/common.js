// Shared helpers for both windows. The Tauri API is exposed as window.__TAURI__.

const tauri = window.__TAURI__;

function invoke(cmd, args) {
  return tauri.core.invoke(cmd, args || {});
}

// Calls `render(state)` now and on every state change from the app.
function subscribe(render) {
  tauri.event.listen("state", (e) => render(e.payload));
  invoke("get_state").then(render);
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
