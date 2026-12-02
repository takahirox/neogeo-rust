import { cpSync, mkdirSync, rmSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const web = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repo = resolve(web, "..");
const dist = resolve(web, "dist");
rmSync(dist, { recursive: true, force: true });
mkdirSync(dist);
execFileSync("cargo", [
  "build", "--locked", "-p", "neogeo-wasm", "--target", "wasm32-unknown-unknown", "--release",
], { cwd: repo, stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: resolve(repo, "target") } });
execFileSync(process.env.WASM_BINDGEN || "wasm-bindgen", [
  "--target", "web", "--no-typescript", "--out-dir", dist,
  resolve(repo, "target/wasm32-unknown-unknown/release/neogeo_wasm.wasm"),
], { stdio: "inherit" });
cpSync(resolve(web, "src"), dist, { recursive: true });
