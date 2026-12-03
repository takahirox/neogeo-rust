import { readFile, readdir } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";

const dist = new URL("../dist/", import.meta.url);
const expected = [
  "SNES-STYLE-LICENSE.txt", "audio.js", "controls.js", "index.html", "main.js",
  "neogeo_wasm.js", "neogeo_wasm_bg.wasm", "storage.js", "style.css",
];
assert.deepEqual((await readdir(dist)).sort(), expected.sort());
for (const asset of expected) {
  const file = await readFile(new URL(asset, dist));
  assert.ok(file.length > 0, asset);
  if (asset === "neogeo_wasm_bg.wasm") {
    assert.equal(file.subarray(0, 4).toString("hex"), "0061736d");
  } else if (asset !== "SNES-STYLE-LICENSE.txt") {
    assert.doesNotMatch(file.toString("utf8"), /fixtures\/generated|data:application\/octet-stream|https?:\/\/(?!github\.com\/takahirox\/neogeo-rust)/);
  }
}
const tracked = execFileSync("git", ["ls-files", "-z"], { cwd: new URL("../../", import.meta.url) }).toString("utf8");
assert.doesNotMatch(tracked, /\.(neo|bin|zip|sp1|sfix|sm1|lo|wasm|rom)(\0|$)/i);
console.log("Production artifact contains only the player, its Wasm core, and the license notice.");
