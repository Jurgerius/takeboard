// Log window: session, reference track, label for the next take, take table.

let current = null;
const fields = ["work", "movement", "bars"];

function render(state) {
  current = state;
  document.getElementById("session").textContent = state.session || "No session";

  // Reference track list (keep the user's open dropdown alone while it has focus).
  const sel = document.getElementById("reference");
  if (document.activeElement !== sel) {
    sel.innerHTML = "";
    if (!state.tracks.length) sel.add(new Option("–", ""));
    for (const t of state.tracks) {
      sel.add(new Option(t.name + (t.armed ? "  ●" : ""), t.name));
    }
    sel.value = state.reference || "";
    sel.disabled = !state.tracks.length;
  }

  const d = state.display;
  const pill = document.getElementById("status");
  pill.className = "status-pill";
  if (d.status === "ok") {
    pill.classList.add(d.rec ? "rec" : "ok");
    const n = d.take != null ? d.take : "–";
    const file = (f) => (f != null ? ` (file ${f})` : "");
    pill.textContent = d.rec
      ? `REC  Take ${n}${d.provisional ? "?" : ""}${file(d.file_take)}`
      : `Take ${n}${file(d.file_take)}  ·  Next ${d.next ?? "–"}${file(d.file_next)}`;
  } else {
    pill.textContent = d.status === "message" ? d.message : "Not verified";
  }
  const warn = d.status === "ok" ? d.warnings.slice() : [];
  if (d.status === "ok" && d.fallback) warn.push("Number from other armed tracks");
  document.getElementById("warnings").textContent = warn.join(" · ");

  // Label for the next take: do not overwrite what is being typed.
  const typing = fields.some((f) => document.activeElement === document.getElementById(f));
  if (!typing) for (const f of fields) document.getElementById(f).value = state.label[f] || "";
  for (const f of fields) document.getElementById(f).disabled = !state.session;
  document.getElementById("apply").disabled = !state.session;

  // Next take number: show the coming number unless the engineer is typing one.
  const nextInput = document.getElementById("next-take");
  if (document.activeElement !== nextInput) {
    nextInput.value = d.status === "ok" && d.next != null ? d.next : "";
  }
  const canSet = !!state.session && d.status === "ok" && d.next != null;
  nextInput.disabled = !canSet;
  document.getElementById("next-set").disabled = !canSet;
  document.getElementById("next-reset").hidden = !state.offset;
  document.getElementById("next-reset").disabled = !state.session;

  const note = document.getElementById("note");
  note.hidden = !state.note;
  note.textContent = state.note || "";
  document.getElementById("on-top").checked = state.on_top;
  document.getElementById("export-csv").disabled = !state.log_path;
  document.getElementById("log-path").textContent = state.log_path
    ? (state.log_in_session ? "Log: session folder" : "Log: app data (session folder not writable)")
    : "";

  // The take being played back is marked in the table.
  const c = state.playing && state.cursor ? state.cursor : null;
  renderTakes(state.takes, c ? c.id : null);
}

function renderTakes(takes, cursorId) {
  const body = document.getElementById("takes");
  // Keep a cell that is being edited.
  if (body.contains(document.activeElement)) return;
  body.innerHTML = "";
  document.getElementById("empty").hidden = takes.length > 0;
  for (const t of takes) {
    const tr = document.createElement("tr");
    if (t.hidden) tr.classList.add("hidden");
    if (t.id === cursorId) tr.classList.add("at-cursor");
    tr.append(
      takeCell(t),
      cell(t.tc_start ?? "–"),
      cell(t.tc_end ?? "–"),
      cell(t.duration != null ? `${t.duration.toFixed(1)} s` : "–"),
    );
    for (const f of fields) tr.append(editCell(t, f));
    const hide = document.createElement("td");
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = t.hidden;
    cb.title = "Hide from exports";
    cb.addEventListener("change", () => invoke("set_hidden", { id: t.id, hidden: cb.checked }));
    hide.append(cb);
    tr.append(hide, cell(t.notes.join(" · "), "notes"));
    body.append(tr);
  }
}

// Board number, with the file's own number when a take offset is used.
function takeCell(t) {
  const td = cell(t.take ?? "–", "num");
  if (t.file_take != null) {
    const f = document.createElement("span");
    f.className = "file";
    f.textContent = `file ${t.file_take}`;
    td.append(f);
  }
  return td;
}

function cell(text, cls) {
  const td = document.createElement("td");
  td.textContent = text;
  if (cls) td.className = cls;
  return td;
}

// Label cells of older takes can be corrected any time (bible).
function editCell(take, field) {
  const td = document.createElement("td");
  const input = document.createElement("input");
  input.type = "text";
  input.value = take[field];
  const save = () => {
    if (input.value === take[field]) return;
    const label = { work: take.work, movement: take.movement, bars: take.bars };
    label[field] = input.value;
    take[field] = input.value;
    invoke("edit_take", { id: take.id, ...label });
  };
  input.addEventListener("blur", save);
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") { e.preventDefault(); input.blur(); }
    if (e.key === "Escape") { input.value = take[field]; input.blur(); }
  });
  td.append(input);
  return td;
}

document.getElementById("label-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const label = {};
  for (const f of fields) label[f] = document.getElementById(f).value;
  invoke("set_label", label);
  document.activeElement.blur();
});

document.getElementById("next-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const input = document.getElementById("next-take");
  const n = Number(input.value.trim());
  if (!Number.isInteger(n) || n < 1) {
    input.select();
    return;
  }
  try {
    await invoke("set_next_take", { next: n });
  } catch (err) {
    console.warn(err);
  }
  input.blur();
});

document.getElementById("next-reset").addEventListener("click", () => {
  invoke("set_next_take", { next: null });
});

document.getElementById("reference").addEventListener("change", (e) => {
  if (e.target.value) invoke("set_reference", { track: e.target.value });
  e.target.blur();
});

document.getElementById("on-top").addEventListener("change", (e) => {
  invoke("set_on_top", { onTop: e.target.checked });
});

document.getElementById("show-take").addEventListener("click", () => invoke("show_take_window"));

// ⌘L jumps to the Work field.
document.addEventListener("keydown", (e) => {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "l") {
    e.preventDefault();
    const w = document.getElementById("work");
    w.focus();
    w.select();
  }
});

subscribe(render);

// Web display for iPads: address and QR code (shown on demand).
document.getElementById("web-show").addEventListener("click", async () => {
  const panel = document.getElementById("web-panel");
  if (!panel.hidden) {
    panel.hidden = true;
    return;
  }
  try {
    const w = await invoke("web_display");
    document.getElementById("web-qr").innerHTML = w.qr_svg;
    document.getElementById("web-url").textContent = w.url;
    document.getElementById("web-ip").textContent = w.ip_url && w.ip_url !== w.url ? `or ${w.ip_url}` : "";
  } catch (e) {
    document.getElementById("web-qr").innerHTML = "";
    document.getElementById("web-url").textContent = String(e);
    document.getElementById("web-ip").textContent = "";
  }
  panel.hidden = false;
});

// CSV export: saved next to the log in the session folder and shown in Finder.
document.getElementById("export-csv").addEventListener("click", async () => {
  const status = document.getElementById("export-status");
  try {
    // The time zone at each take's REC start (summer or winter time), in minutes east of UTC.
    const offsets = {};
    for (const t of (current && current.takes) || []) {
      offsets[t.recorded_at] = -new Date(t.recorded_at).getTimezoneOffset();
    }
    const path = await invoke("export_csv", { utcOffsetMin: -new Date().getTimezoneOffset(), offsets });
    status.textContent = `Saved ${path.split("/").pop()}`;
    status.title = path;
  } catch (e) {
    status.textContent = String(e);
    status.title = "";
  }
});
