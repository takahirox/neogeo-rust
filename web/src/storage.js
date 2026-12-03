const NAME = "neogeo-rust";
const STORE = "local";
const LIBRARY = "library";
const pending = new Map();
const deviceBaselines = new Map();

function isDevice(key) {
  return key === "card" || key.startsWith("backup:");
}

function isEditedList(key) {
  return key === LIBRARY || key.startsWith("states:");
}

function sameBytes(a, b) {
  return a === b || (a instanceof Uint8Array && b instanceof Uint8Array
    && a.length === b.length && a.every((value, index) => value === b[index]));
}

function editStates(stored, changes, atCapacity = () => {}) {
  const states = (stored ?? []).slice();
  for (const { add, remove } of changes) {
    if (add) {
      if (states.length >= 20) atCapacity();
      else states.unshift(add);
    } else {
      const index = states.findIndex(entry => remove.id ? entry.id === remove.id
        : !entry.id && entry.taken === remove.taken && sameBytes(entry.data, remove.data));
      if (index !== -1) states.splice(index, 1);
    }
  }
  return states;
}

function editList(key, stored, changes, atCapacity) {
  if (key !== LIBRARY) return editStates(stored, changes, atCapacity);
  let games = stored ?? [];
  for (const { game, name } of changes) {
    games = games.filter(entry => entry.game !== game);
    if (name !== undefined) games.unshift({ game, name });
  }
  return games;
}

export class DeviceConflict extends Error {
  constructor() {
    super("Another tab changed this save device. Export your current data before reloading.");
  }
}

export class StateLimit extends Error {
  constructor() {
    super("Remove a saved state before adding another.");
  }
}
let connection;
let writing = Promise.resolve();

function database() {
  connection ??= new Promise((resolve, reject) => {
    const request = indexedDB.open(NAME, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      request.result.onversionchange = () => {
        request.result.close();
        connection = undefined;
      };
      resolve(request.result);
    };
  }).catch(error => {
    connection = undefined;
    throw error;
  });
  return connection;
}

export async function get(key) {
  if (!isEditedList(key) && pending.has(key)) return pending.get(key);
  const db = await database();
  return new Promise((resolve, reject) => {
    const request = db.transaction(STORE).objectStore(STORE).get(key);
    request.onsuccess = () => {
      if (isEditedList(key)) {
        resolve(editList(key, request.result, pending.get(key) ?? []));
        return;
      }
      if (pending.has(key)) {
        resolve(pending.get(key));
        return;
      }
      if (isDevice(key)) deviceBaselines.set(key, request.result);
      resolve(request.result);
    };
    request.onerror = () => reject(request.error);
  });
}

export function stage(key, data) {
  pending.set(key, data);
}

export function pendingDevices() {
  return Array.from(pending.keys()).filter(isDevice);
}

export function stageGame(game, file, name) {
  // Stage the file alongside its library edit so both commit together.
  pending.set(`game:${game}`, file);
  pending.set(LIBRARY, [...(pending.get(LIBRARY) ?? []), { game, name }]);
}

export function stageState(key, change) {
  pending.set(key, [...(pending.get(key) ?? []), change]);
}

export function flush() {
  writing = writing.catch(() => {}).then(async () => {
    if (!pending.size) return;
    const db = await database();
    const batch = Array.from(pending);
    const conflicts = new Set();
    let stateLimit = false;
    await new Promise((resolve, reject) => {
      const transaction = db.transaction(STORE, "readwrite");
      const store = transaction.objectStore(STORE);
      transaction.oncomplete = resolve;
      transaction.onabort = () => reject(transaction.error);
      try {
        for (const [key, data] of batch) {
          if (isEditedList(key)) {
            // Serialize each edit with other tabs in the same read/write transaction.
            const list = store.get(key);
            list.onsuccess = () => {
              const updated = editList(key, list.result, data, () => { stateLimit = true; });
              store.put(updated, key);
            };
            continue;
          }
          if (!isDevice(key)) {
            if (data === undefined) store.delete(key);
            else store.put(data, key);
            continue;
          }
          const check = store.get(key);
          check.onsuccess = () => {
            if (sameBytes(check.result, deviceBaselines.get(key)) || sameBytes(check.result, data)) {
              store.put(data, key);
            } else {
              conflicts.add(key);
            }
          };
        }
      } catch (error) {
        transaction.abort();
        reject(error);
      }
    });
    for (const [key, data] of batch) {
      if (conflicts.has(key)) continue;
      if (isDevice(key)) deviceBaselines.set(key, data);
      if (pending.get(key) === data) pending.delete(key);
      else if (isEditedList(key)) pending.set(key, pending.get(key).slice(data.length));
    }
    if (stateLimit) throw new StateLimit();
    if (conflicts.size) throw new DeviceConflict();
  });
  return writing;
}
