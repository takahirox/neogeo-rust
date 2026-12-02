import init, { Player, validateBios } from "./neogeo_wasm.js";
import * as audio from "./audio.js";
import * as controls from "./controls.js";
import * as storage from "./storage.js";

const $ = id => document.getElementById(id);
const canvas = $("video");
const pixels = canvas.getContext("2d", { alpha: false });
const status = $("status");
const screen = canvas.closest(".screen");
const biosLimit = 1024 * 1024;
const cartridgeLimit = 192 * biosLimit;
const stateLimit = 768 * 1024;
const dataPrefix = new TextEncoder().encode("NGSAVE1");
const config = ["display", "scale", "speed", "volume"];

let player;
let current;
let firmware;
let selectedMode;
let library = [];
let states = [];
let playing = false;
let faulted = false;
let busy = false;
let muted = false;
let lastTime;
let elapsed = 0;
let speedActive = false;
let storageIssue = false;
let lastCard;
let lastBackup;

function message(text, error = false) {
  status.textContent = text;
  status.toggleAttribute("data-error", error);
  const dialog = document.querySelector("dialog[open] .dialog-status");
  if (dialog) {
    dialog.textContent = text;
    dialog.hidden = !text;
    dialog.toggleAttribute("data-error", error);
  }
}

function show() {
  $("play").disabled = !player || faulted;
  $("play").textContent = playing ? "Pause" : "Play";
  $("reset").disabled = !player;
  $("states").disabled = !player || faulted;
  $("forget-bios").disabled = !firmware;
  $("empty").hidden = Boolean(player);
  $("bios-name").textContent = firmware?.name ?? "No BIOS selected";
  $("game-name").textContent = current?.name ?? "No cartridge loaded";
  $("select-coin").textContent = selectedMode === "mvs" ? "Coin" : "Select";
  showSaveDevices();
}

function updateSaveActions() {
  const kind = $("save-kind");
  const unavailable = !kind.value || kind.selectedOptions[0].disabled;
  $("export-save").disabled = unavailable;
  $("import-save").disabled = unavailable || !player || !["card", "backup"].includes(kind.value);
}

function showSaveDevices() {
  const pending = storage.pendingDevices();
  const kind = $("save-kind");
  const previous = kind.value;
  kind.querySelector('[value="card"]').disabled = !player && !pending.includes("card");
  kind.querySelector('[value="backup"]').disabled = current?.mode !== "mvs";
  const backups = pending.filter(key => key.startsWith("backup:") && key !== current?.backupKey);
  const options = Array.from(kind.querySelectorAll("[data-pending]"));
  for (const option of options) {
    if (!backups.includes(option.value)) option.remove();
  }
  for (const key of backups) {
    if (options.some(option => option.value === key)) continue;
    const id = key.slice("backup:".length);
    const option = new Option(`Pending MVS cabinet RAM (BIOS ${id.slice(0, 12)})`, key);
    option.dataset.pending = "";
    option.title = id;
    kind.add(option);
  }
  const available = Array.from(kind.options).filter(option => !option.disabled);
  if (!available.some(option => option.value === previous)) kind.value = available[0]?.value ?? "";
  $("save-data").disabled = available.length === 0;
  updateSaveActions();
}

function draw() {
  if (!player) {
    pixels.clearRect(0, 0, canvas.width, canvas.height);
    delete canvas.dataset.frame;
    return;
  }
  const data = player.framebuffer();
  pixels.putImageData(new ImageData(new Uint8ClampedArray(data.buffer, data.byteOffset, data.byteLength), 320, 224), 0, 0);
  canvas.dataset.frame = String(player.frame());
}

function clearTiming(suspend = false) {
  controls.clear();
  audio.clear(suspend);
  elapsed = 0;
  lastTime = undefined;
  speedActive = false;
}

function unlock() {
  if (!document.hidden) void audio.unlock().catch(error => message(`Audio unavailable. ${error.message}`, true));
}

function equal(a, b) {
  return a && b && a.length === b.length && a.every((value, i) => value === b[i]);
}

function collect() {
  if (!player) return;
  const card = player.card();
  if (!equal(card, lastCard)) {
    storage.stage("card", card);
    lastCard = card;
  }
  if (current.mode === "mvs") {
    const backup = player.backup();
    if (!equal(backup, lastBackup)) {
      storage.stage(current.backupKey, backup);
      lastBackup = backup;
    }
  }
}

async function flush() {
  try {
    await storage.flush();
    if (storageIssue) message("Local storage recovered.");
    storageIssue = false;
  } catch (error) {
    if (error instanceof storage.StateLimit) {
      message(error.message, true);
      return;
    }
    storageIssue = true;
    message(error instanceof storage.DeviceConflict ? error.message
      : "Local storage failed. Save data is still available to export or retry in this tab.", true);
  } finally {
    showSaveDevices();
  }
}

async function read(key, fallback) {
  try { return (await storage.get(key)) ?? fallback; }
  catch {
    storageIssue = true;
    message("Local storage is unavailable.", true);
    return fallback;
  }
}

function updateSettings(persist = true) {
  screen.dataset.display = $("display").value;
  screen.dataset.scale = $("scale").value;
  $("mute").setAttribute("aria-pressed", String(muted));
  $("mute").textContent = muted ? "Unmute" : "Mute";
  audio.settings(Number($("volume").value) / 100, muted);
  if (persist) {
    storage.stage("preferences", { ...Object.fromEntries(config.map(id => [id, $(id).value])), mode: selectedMode, muted });
    void flush();
  }
}

async function bytes(file, limit) {
  if (!file || file.size < 1 || file.size > limit) throw new Error("File is empty or exceeds the import limit.");
  return new Uint8Array(await file.arrayBuffer());
}

async function replace(file, bios, mode, selectedName) {
  if (!bios) throw new Error("Open a BIOS ZIP for the selected system first.");
  const [gameBytes, biosBytes] = await Promise.all([bytes(file, cartridgeLimit), bytes(bios, biosLimit)]);
  const next = new Player(gameBytes, biosBytes, mode);
  const game = next.cartridge_id();
  const system = next.bios_id();
  const backupKey = `backup:${system}`;
  const statesKey = `states:${game}:${system}`;
  let history;
  try {
    next.run_frame(0, 0, 0, 0);
    next.reset();
    history = await read(statesKey, []);
    // Capture writes made while the archive and history were loading.
    collect();
    const sharesBackup = current?.mode === "mvs" && current.backupKey === backupKey;
    // Read only devices the new machine will adopt. Shared devices keep the
    // outgoing machine's data and its original conflict baseline.
    const [card, backup] = await Promise.all([
      player ? undefined : read("card", undefined),
      mode === "mvs" && !sharesBackup ? read(backupKey, undefined) : undefined,
    ]);
    // The old machine can advance during async reads. Prefer its current
    // data for anything shared with the incoming machine.
    const latestCard = player?.card() ?? card;
    const latestBackup = sharesBackup ? player.backup() : backup;
    if (latestCard) next.set_card(latestCard);
    if (latestBackup) next.set_backup(latestBackup);
  } catch (error) {
    next.free();
    throw error;
  }
  collect();
  clearTiming();
  player?.free();
  player = next;
  current = { game, system, backupKey, statesKey, file, name: selectedName, mode };
  selectedMode = mode;
  states = history;
  firmware = bios;
  playing = true;
  faulted = false;
  lastCard = player.card();
  lastBackup = mode === "mvs" ? player.backup() : undefined;
  library = [{ game, name: selectedName }, ...library.filter(entry => entry.game !== game)];
  storage.stageGame(game, file, selectedName);
  message(storageIssue ? "Playing with limited local storage." : "");
  draw();
  show();
  $("games-dialog").close();
  canvas.focus({ preventScroll: true });
  await flush();
}

function handle(action) {
  return async (...args) => {
    if (busy) return;
    busy = true;
    try { await action(...args); }
    catch (error) { message(error.message, true); }
    finally { busy = false; }
  };
}

async function withFile(id, action) {
  const input = $(id);
  const [file] = input.files;
  input.value = "";
  if (file) await action(file);
}

function stopMachine() {
  collect();
  clearTiming();
  player?.free();
  player = undefined;
  current = undefined;
  playing = false;
  faulted = false;
  draw();
}

function button(label, action) {
  const item = document.createElement("button");
  item.type = "button";
  item.textContent = label;
  item.addEventListener("click", handle(action));
  return item;
}

function renderLibrary() {
  $("game-list").replaceChildren(...library.map(({ game, name }) => {
    const entry = document.createElement("li");
    entry.append(button(name, async () => {
      unlock();
      await replace(await read(`game:${game}`, undefined), firmware, $("mode").value, name);
    }), button(`Remove ${name}`, async () => {
      library = library.filter(item => item.game !== game);
      storage.stageGame(game);
      await flush();
      library = await read("library", library);
      renderLibrary();
    }));
    return entry;
  }));
}

function download(data, name) {
  const a = document.createElement("a");
  a.download = name;
  a.href = URL.createObjectURL(new Blob([data], { type: "application/octet-stream" }));
  a.click();
  const url = a.href;
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function renderStates() {
  $("state-list").replaceChildren(...states.map(entry => {
    const row = document.createElement("li");
    const title = document.createElement("span");
    title.textContent = new Date(entry.taken).toLocaleString();
    row.append(title, button("Load", () => {
      player.load_state(entry.data);
      clearTiming();
      draw();
      $("state-dialog").close();
    }), button("Export", () => download(entry.data, "neogeo.ngstate")), button("Remove", async () => {
      states = states.filter(state => state !== entry);
      await changeStates({ remove: entry });
    }));
    return row;
  }));
}

async function addState(data) {
  if (states.length >= 20) throw new Error("Remove a saved state before adding another.");
  const entry = { id: crypto.getRandomValues(new Uint32Array(4)).join("-"), taken: Date.now(), data };
  states = [entry, ...states];
  await changeStates({ add: entry });
}

async function changeStates(change) {
  const { statesKey } = current;
  storage.stageState(statesKey, change);
  await flush();
  states = await read(statesKey, states);
  renderStates();
}

function showDialog(id) {
  clearTiming();
  const notice = $(id).querySelector(".dialog-status");
  if (notice) notice.hidden = true;
  $(id).showModal();
}

function saveDescriptor() {
  const kind = $("save-kind").value;
  if (kind === "backup" && current?.mode === "mvs") {
    return { id: current.system, type: 2, length: 65536, data: () => player.backup(), set: data => player.set_backup(data), filename: "cabinet.ngbackup" };
  }
  if (kind === "card") {
    return {
      id: "0".repeat(64), type: 1, length: 2048, filename: "memory-card.ngcard",
      data: () => player ? player.card() : storage.get("card"),
      set: player ? data => player.set_card(data) : undefined,
    };
  }
  if (kind.startsWith("backup:") && storage.pendingDevices().includes(kind)) {
    return { id: kind.slice("backup:".length), type: 2, length: 65536, data: () => storage.get(kind), filename: "cabinet.ngbackup" };
  }
  throw new Error("Choose a save device for the current system.");
}

function saveHeader({ id, type }) {
  const result = new Uint8Array(dataPrefix.length + 1 + 32);
  result.set(dataPrefix);
  result[dataPrefix.length] = type;
  for (let i = 0; i < 32; i++) result[dataPrefix.length + 1 + i] = Number.parseInt(id.slice(i * 2, i * 2 + 2), 16);
  return result;
}

async function app() {
  await init();
  message("");
  const saved = await read("preferences", {});
  for (const id of ["mode", ...config]) {
    if (saved[id] !== undefined) {
      const old = $(id).value;
      $(id).value = saved[id];
      if (!$(id).value) $(id).value = old;
    }
    if (id !== "mode") $(id).addEventListener("change", () => updateSettings());
  }
  muted = saved.muted === true;
  library = await read("library", []);
  selectedMode = $("mode").value;
  firmware = await read(`bios:${selectedMode}`, undefined);
  updateSettings(false);
  show();
  controls.bind(unlock);

  $("play").addEventListener("click", () => {
    playing = !playing;
    clearTiming();
    if (playing) { unlock(); canvas.focus({ preventScroll: true }); }
    else { collect(); void flush(); }
    show();
  });
  $("reset").addEventListener("click", handle(() => {
    clearTiming();
    player.reset();
    faulted = false;
    playing = true;
    unlock();
    draw();
    show();
    message("");
    canvas.focus({ preventScroll: true });
  }));
  $("mute").addEventListener("click", () => { muted = !muted; updateSettings(); if (!muted) unlock(); });
  $("volume").addEventListener("input", () => audio.settings(Number($("volume").value) / 100, muted));
  $("fullscreen").addEventListener("click", handle(async () => {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await $("presentation").requestFullscreen();
  }));
  document.addEventListener("fullscreenchange", () => {
    $("fullscreen").textContent = document.fullscreenElement ? "Exit fullscreen" : "Fullscreen";
    clearTiming();
  });
  $("pick-game").addEventListener("click", handle(async () => {
    library = await read("library", library);
    renderLibrary();
    showDialog("games-dialog");
  }));
  $("states").addEventListener("click", handle(async () => {
    states = await read(current.statesKey, states);
    renderStates();
    showDialog("state-dialog");
  }));
  $("save-data").addEventListener("click", () => showDialog("save-dialog"));
  $("save-kind").addEventListener("change", updateSaveActions);
  for (const close of document.querySelectorAll("[data-close]")) {
    close.addEventListener("click", () => close.closest("dialog").close());
  }
  for (const [control, id] of [
    ["open-game", "game-file"], ["pick-bios", "bios-file"], ["import-state", "state-file"], ["import-save", "save-file"],
  ]) {
    $(control).addEventListener("click", () => {
      if (!busy) {
        if (control === "open-game") $("games-dialog").close();
        if (control === "open-game" || control === "pick-bios") unlock();
        $(id).click();
      }
    });
  }
  $("game-file").addEventListener("change", handle(() => withFile("game-file", file => replace(file, firmware, $("mode").value, file.name))));
  $("bios-file").addEventListener("change", handle(() => withFile("bios-file", async file => {
    const mode = $("mode").value;
    const data = await bytes(file, biosLimit);
    validateBios(data, mode);
    if (player) await replace(current.file, file, mode, current.name);
    firmware = file;
    storage.stage(`bios:${mode}`, file);
    show();
    await flush();
  })));
  let requestedMode;
  const changeMode = handle(async () => {
    while (requestedMode !== undefined) {
      const mode = requestedMode;
      if (mode === selectedMode) break;
      try {
        const selected = await read(`bios:${mode}`, undefined);
        if (requestedMode !== mode) continue;
        if (player && selected) {
          await replace(current.file, selected, mode, current.name);
        } else {
          stopMachine();
          firmware = selected;
          selectedMode = mode;
          show();
        }
        updateSettings();
      } catch (error) {
        message(error.message, true);
      }
      if (requestedMode === mode) break;
    }
    requestedMode = undefined;
    $("mode").value = selectedMode;
  });
  $("mode").addEventListener("change", () => {
    if (!busy || requestedMode !== undefined) {
      requestedMode = $("mode").value;
      if (!busy) void changeMode();
    } else {
      $("mode").value = selectedMode;
    }
  });
  $("forget-bios").addEventListener("click", handle(async () => {
    stopMachine();
    storage.stage(`bios:${$("mode").value}`, undefined);
    firmware = undefined;
    show();
    await flush();
  }));
  $("capture").addEventListener("click", handle(() => addState(player.save_state())));
  $("state-file").addEventListener("change", handle(() => withFile("state-file", async file => {
    const state = await bytes(file, stateLimit);
    if (states.length >= 20) throw new Error("Remove a saved state before importing another.");
    const currentState = player.save_state();
    player.load_state(state);
    player.load_state(currentState);
    await addState(state);
  })));
  $("retry-save").addEventListener("click", () => { collect(); void flush(); });
  $("export-save").addEventListener("click", handle(async () => {
    const device = saveDescriptor();
    const header = saveHeader(device);
    const result = new Uint8Array(header.length + device.length);
    result.set(header, 0);
    result.set(await device.data(), header.length);
    download(result, device.filename);
  }));
  $("save-file").addEventListener("change", handle(() => withFile("save-file", async file => {
    const device = saveDescriptor();
    if (!device.set) throw new Error("Open a game with the matching save device before replacing its data.");
    const header = saveHeader(device);
    const replacement = await bytes(file, header.length + device.length);
    if (replacement.length !== header.length + device.length || !equal(replacement.subarray(0, header.length), header)) {
      throw new Error("Save data belongs to a different device or BIOS, or has an invalid size.");
    }
    device.set(replacement.subarray(header.length));
    collect();
    await flush();
  })));

  window.addEventListener("blur", () => { clearTiming(); collect(); void flush(); });
  document.addEventListener("visibilitychange", () => {
    clearTiming(document.hidden);
    collect();
    void flush();
    if (!document.hidden && playing) unlock();
  });
  window.addEventListener("pagehide", () => {
    clearTiming(true);
    collect();
    void flush();
  });
  requestAnimationFrame(step);
}

function step(now) {
  requestAnimationFrame(step);
  if (!player || !playing || document.hidden || document.querySelector("dialog[open]")) {
    lastTime = undefined;
    return;
  }
  const { bits, speed } = controls.sample(current.mode);
  if (speed !== speedActive) {
    speedActive = speed;
    audio.clear();
  }
  const multiplier = speedActive ? Number($("speed").value) : 1;
  const frameMs = player.frame_ms();
  const delta = lastTime === undefined ? frameMs : Math.max(0, now - lastTime);
  lastTime = now;
  if (delta > 100) audio.clear();
  elapsed = Math.min(elapsed + delta * multiplier, frameMs * 5);
  let changed = false;
  try {
    while (elapsed + 0.001 >= frameMs) {
      player.run_frame(...bits);
      if (!speedActive) audio.append(player.audio(), player.sample_rate());
      elapsed -= frameMs;
      changed = true;
      if (player.frame() % 30n === 0n) { collect(); void flush(); }
    }
    if (changed) draw();
  } catch (error) {
    collect();
    void flush();
    playing = false;
    faulted = true;
    clearTiming();
    show();
    message(error.message, true);
  }
}

app().catch(error => message(`Emulator unavailable. ${error.message}`, true));
