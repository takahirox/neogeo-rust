const NAME = "neogeo-rust";
const STORE = "local";
const pending = new Map();
const deviceBaselines = new Map();

function isDevice(key) {
  return key === "card" || key.startsWith("backup:");
}

function sameBytes(a, b) {
  return a === b || (a instanceof Uint8Array && b instanceof Uint8Array
    && a.length === b.length && a.every((value, index) => value === b[index]));
}

export class DeviceConflict extends Error {
  constructor() {
    super("Another tab changed this save device. Export your current data before reloading.");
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
  if (pending.has(key)) return pending.get(key);
  const db = await database();
  return new Promise((resolve, reject) => {
    const request = db.transaction(STORE).objectStore(STORE).get(key);
    request.onsuccess = () => {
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

export function flush() {
  writing = writing.catch(() => {}).then(async () => {
    if (!pending.size) return;
    const db = await database();
    const batch = Array.from(pending);
    const conflicts = new Set();
    await new Promise((resolve, reject) => {
      const transaction = db.transaction(STORE, "readwrite");
      const store = transaction.objectStore(STORE);
      transaction.oncomplete = resolve;
      transaction.onabort = () => reject(transaction.error);
      try {
        for (const [key, data] of batch) {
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
    }
    if (conflicts.size) throw new DeviceConflict();
  });
  return writing;
}
