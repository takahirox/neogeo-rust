import { createServer } from "node:http";
import { readFile } from "node:fs/promises";

const base = "/neogeo-rust/";
const types = { html: "text/html", js: "text/javascript", css: "text/css", wasm: "application/wasm", txt: "text/plain" };

createServer(async (request, response) => {
  const path = new URL(request.url, "http://localhost").pathname;
  if (request.method !== "GET" || !path.startsWith(base)) {
    response.writeHead(404).end();
    return;
  }
  const leaf = path.slice(base.length) || "index.html";
  if (!/^[\w.-]+\.(html|js|css|wasm|txt)$/.test(leaf)) {
    response.writeHead(404).end();
    return;
  }
  try {
    const file = await readFile(new URL(`../dist/${leaf}`, import.meta.url));
    response.writeHead(200, { "Content-Type": types[leaf.split(".").at(-1)] }).end(file);
  } catch {
    response.writeHead(404).end();
  }
}).listen(Number(process.env.PORT || 8080), "127.0.0.1");
