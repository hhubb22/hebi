import { createServer } from "node:http";
import { readFileSync } from "node:fs";
import { once } from "node:events";

// Serve only the adapter and its compiled module. Books never reach HTTP.
export async function serve(port = 0) {
  const assets = new Map();
  for (const file of ["index.html", "book.css", "book.js", "book-worker.js", "sidecar.js",
    "chapter.html", "chapter.js", "cfi-map.js"]) {
    const type = file.endsWith(".js") ? "text/javascript" : file.endsWith(".css") ? "text/css" : "text/html";
    assets.set(file === "index.html" ? "/" : `/${file}`, [type, new URL(file, import.meta.url)]);
  }
  assets.set("/reader-base.css", ["text/css",
    new URL("../../assets/reader-base.css", import.meta.url)]);
  assets.set("/reader.wasm", ["application/wasm",
    new URL("../../target/wasm32-unknown-unknown/release/examples/web_reader.wasm", import.meta.url)]);
  const server = createServer((req, res) => {
    const asset = assets.get(req.url);
    if (!asset) return res.writeHead(404).end();
    const [type, path] = asset;
    let body;
    try { body = readFileSync(path); } catch { return res.writeHead(404).end(); }
    res.writeHead(200, { "Content-Type": type, "Cache-Control": "no-store", "X-Content-Type-Options": "nosniff" });
    res.end(body);
  });
  server.listen(port, "127.0.0.1");
  await once(server, "listening");
  return { server, url: `http://127.0.0.1:${server.address().port}` };
}

if (import.meta.main) console.log((await serve(4173)).url);
