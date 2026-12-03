const keys = new Set();
const speedKeys = new Set();
const pointers = new Map();
const buttonKeys = new Map();
const dpad = document.querySelector("#dpad");
const keyMap = [
  ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "KeyZ", "KeyX", "KeyA", "KeyS"],
  ["KeyI", "KeyK", "KeyJ", "KeyL", "KeyV", "KeyB", "KeyN", "KeyM"],
];
const controls = new Set([
  ...keyMap.flat(), "Enter", "ShiftLeft", "ShiftRight", "KeyO", "KeyP", "Digit1", "Digit2",
  "Digit3", "Digit4", "KeyF",
]);
const blockedPads = new Set();
let speedPointer;

export function clear() {
  keys.clear();
  speedKeys.clear();
  pointers.clear();
  buttonKeys.clear();
  speedPointer = undefined;
  for (const button of document.querySelectorAll(".touch [data-held]")) button.removeAttribute("data-held");
  for (const pad of navigator.getGamepads?.() ?? []) if (pad) blockedPads.add(pad.index);
}

function direction(event) {
  const bounds = dpad.getBoundingClientRect();
  const x = (event.clientX - bounds.left) / bounds.width - 0.5;
  const y = (event.clientY - bounds.top) / bounds.height - 0.5;
  const result = (y < -0.12 ? 1 : y > 0.12 ? 2 : 0) | (x < -0.12 ? 4 : x > 0.12 ? 8 : 0);
  if (Math.max(Math.abs(x), Math.abs(y)) > 0.8) return 0;
  return result;
}

function refreshTouch() {
  const masks = [...pointers.values(), ...buttonKeys.values()];
  for (const button of document.querySelectorAll(".touch button")) {
    const held = button.dataset.system
      ? masks.some(entry => entry.system === button.dataset.system)
      : masks.some(entry => entry.bits & Number(button.dataset.pad));
    button.toggleAttribute("data-held", held);
  }
}

export function bind(onGesture) {
  const touch = document.querySelector(".touch");
  const speedSelect = document.querySelector("#speed");
  window.addEventListener("keydown", event => {
    const { code, target } = event;
    if (event.altKey || event.ctrlKey || event.metaKey || document.querySelector("dialog[open]")) return;
    const button = target.closest?.(".touch button");
    if (button && (code === "Space" || code === "Enter")) {
      event.preventDefault();
      if (!event.repeat) {
        buttonKeys.set(code, { system: button.dataset.system, bits: Number(button.dataset.pad) || 0 });
        refreshTouch();
        onGesture();
      }
      return;
    }
    const fromSpeedSelect = code === "KeyF" && target === speedSelect;
    if (!controls.has(code) || (!fromSpeedSelect && target.closest?.("button, select, input, summary, a"))) return;
    event.preventDefault();
    if (!event.repeat) {
      if (fromSpeedSelect) document.querySelector("#video").focus({ preventScroll: true });
      keys.add(code);
      onGesture();
    }
  });
  window.addEventListener("keyup", event => {
    keys.delete(event.code);
    speedKeys.delete(event.code);
    if (buttonKeys.delete(event.code)) refreshTouch();
  });
  touch.addEventListener("focusout", () => {
    if (!buttonKeys.size) return;
    buttonKeys.clear();
    refreshTouch();
  });
  touch.addEventListener("pointerdown", event => {
    const d = dpad.contains(event.target);
    const button = event.target.closest("button");
    if (!d && !button) return;
    event.preventDefault();
    const item = { d, system: button?.dataset.system, bits: d ? direction(event) : Number(button.dataset.pad) || 0 };
    pointers.set(event.pointerId, item);
    touch.setPointerCapture(event.pointerId);
    refreshTouch();
    onGesture();
  });
  touch.addEventListener("pointermove", event => {
    const item = pointers.get(event.pointerId);
    if (!item?.d) return;
    item.bits = direction(event);
    refreshTouch();
  });
  for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) {
    touch.addEventListener(type, event => {
      pointers.delete(event.pointerId);
      refreshTouch();
    });
  }
  const speed = document.querySelector("#hold-speed");
  speed.addEventListener("keydown", event => {
    if ((event.code !== "Space" && event.code !== "Enter") || event.altKey || event.ctrlKey || event.metaKey) return;
    event.preventDefault();
    if (!event.repeat) {
      speedKeys.add(event.code);
      onGesture();
    }
  });
  speed.addEventListener("blur", () => speedKeys.clear());
  speed.addEventListener("pointerdown", event => {
    speed.setPointerCapture(event.pointerId);
    speedPointer = event.pointerId;
  });
  for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) {
    speed.addEventListener(type, event => {
      if (speedPointer === event.pointerId) speedPointer = undefined;
    });
  }
  window.addEventListener("gamepaddisconnected", event => blockedPads.delete(event.gamepad.index));
}

export function sample(mode) {
  const players = keyMap.map(list => list.reduce((bits, key, i) => bits | (keys.has(key) ? 1 << i : 0), 0));
  const start = [keys.has("Enter"), keys.has("KeyO")];
  const select = [keys.has("ShiftLeft") || keys.has("ShiftRight"), keys.has("KeyP")];
  let speed = keys.has("KeyF") || speedKeys.size > 0 || speedPointer !== undefined;
  for (const entry of [...pointers.values(), ...buttonKeys.values()]) {
    players[0] |= entry.bits;
    start[0] ||= entry.system === "start";
    select[0] ||= entry.system === "select";
  }
  const pads = Array.from(navigator.getGamepads?.() ?? []).filter(pad => pad?.mapping === "standard").slice(0, 2);
  pads.forEach((pad, i) => {
    const pressed = index => pad.buttons[index]?.pressed === true;
    if (blockedPads.has(pad.index)) {
      if (!pad.buttons.some(button => button.pressed) && !pad.axes.some(value => Math.abs(value) > 0.5)) {
        blockedPads.delete(pad.index);
      }
      return;
    }
    const [x, y] = pad.axes;
    if (pressed(12) || y < -0.5) players[i] |= 1;
    if (pressed(13) || y > 0.5) players[i] |= 2;
    if (pressed(14) || x < -0.5) players[i] |= 4;
    if (pressed(15) || x > 0.5) players[i] |= 8;
    [0, 1, 2, 3].forEach((button, bit) => { if (pressed(button)) players[i] |= 16 << bit; });
    start[i] ||= pressed(9);
    select[i] ||= pressed(8);
    if (i === 0) speed ||= pressed(5);
  });
  const aes = mode === "aes";
  const starts = (+start[0]) | (+start[1] << 2) | (aes ? (+select[0] << 1) | (+select[1] << 3) : 0);
  const cabinet = aes ? 0 : ((keys.has("Digit1") || select[0]) ? 1 : 0)
    | ((keys.has("Digit2") || select[1]) ? 2 : 0) | (keys.has("Digit3") ? 4 : 0) | (keys.has("Digit4") ? 8 : 0);
  return { bits: [...players, starts, cabinet], speed };
}
