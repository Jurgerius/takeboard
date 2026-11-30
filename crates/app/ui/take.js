// Floating take window: big take number, REC and running time, label, connection dots.

let current = null;

function render(state) {
  current = state;
  const d = state.display;
  const body = document.body;
  const ok = d.status === "ok";
  // While playing back, the window shows the take being played (the take under the play
  // start; PTSL has no live playhead), on a green background.
  const played = ok && !d.rec && state.playing && state.cursor ? state.cursor : null;
  body.classList.toggle("rec", ok && d.rec);
  body.classList.toggle("playing", !!played);
  // Rule 1: not verified = grey, no number, no REC, no text until the message comes.
  body.classList.toggle("dimmed", !ok);

  const number = document.getElementById("number");
  const message = document.getElementById("message");
  message.textContent = d.status === "message" ? d.message : "";
  number.style.display = ok ? "" : "none";
  const shownTake = played ? played.take : d.take;
  number.textContent = ok && shownTake != null ? shownTake : ok ? "–" : "";
  number.classList.toggle("provisional", ok && !played && d.provisional);

  document.getElementById("label").textContent = played
    ? played.label
    : ok ? labelText(state.label) : "";
  tick();

  const warn = ok ? d.warnings.slice() : [];
  if (ok && d.fallback) warn.push("number from other tracks");
  document.getElementById("warnings").textContent = warn.join(" · ");

  const connected = d.status !== "message" || d.message === "No session";
  setDot("dot-pt", connected, !connected);
  setDot("dot-session", !!state.session, d.message === "No session");
  const refArmed = state.tracks.some((t) => t.name === state.reference && t.armed);
  setDot("dot-ref", !!state.reference && refArmed, !!state.reference && !refArmed);
  document.getElementById("ref").textContent = state.reference || "Reference";
}

function setDot(id, on, bad) {
  const el = document.getElementById(id);
  el.classList.toggle("on", on);
  el.classList.toggle("bad", !on && bad);
}

// Running time while REC, "Next: NN" between takes.
function tick() {
  if (!current) return;
  const d = current.display;
  const sub = document.getElementById("sub");
  if (d.status !== "ok") {
    setText(sub, "");
  } else if (document.body.classList.contains("playing")) {
    setText(sub, `Playing${file(current.cursor.file_take)}`);
  } else if (d.rec) {
    setText(sub, `REC ${elapsed(d.rec_since)}${d.provisional ? " · provisional" : ""}${file(d.file_take)}`);
  } else {
    setText(sub, d.next != null ? `Next: ${d.next}${file(d.file_next)}` : "");
  }
}

// Writes only a changed text, so the 250 ms tick redraws nothing between takes.
function setText(el, text) {
  if (el.textContent !== text) el.textContent = text;
}

// The number in Pro Tools' file name when a take offset is used.
function file(n) {
  return n != null ? ` · file ${n}` : "";
}

setInterval(tick, 250);
subscribe(render);
