// Run from the repository root after building the web_cpu WASM example.
import { createServer } from "node:http";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { once } from "node:events";

const { chromium } = createRequire(import.meta.url)("../../target/web-test/node_modules/playwright-core");
const baseCss = readFileSync("assets/reader-base.css", "utf8");
const readerHtml = readFileSync("examples/web/reader.html", "utf8")
  .replace("/* @hebi-reader-base-css */", baseCss);
const assets = new Map([
  ["/", ["text/html", '<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><link rel="stylesheet" href="/reader-base.css"><body><script type="module" src="/probe.js"></script>']],
  ["/reader-base.css", ["text/css", baseCss]],
  ["/reader.html", ["text/html", readerHtml]],
  ["/probe.js", ["text/javascript", readFileSync("examples/web/probe.js")]],
  ["/worker.js", ["text/javascript", readFileSync("examples/web/worker.js")]],
  ["/cpu.wasm", ["application/wasm", readFileSync("target/wasm32-unknown-unknown/release/examples/web_cpu.wasm")]],
]);

const server = createServer((req, res) => {
  const asset = assets.get(req.url);
  if (!asset) return res.writeHead(404).end();
  res.writeHead(200, { "Content-Type": asset[0], "Cache-Control": "no-store" });
  res.end(asset[1]);
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
let browser;
try {
  const url = "http://127.0.0.1:" + server.address().port;
  browser = await chromium.launch({ channel: process.env.HEBI_BROWSER || "msedge", headless: true });
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", error => errors.push(error));
  await page.goto(url);
  const [rectangles, worker] = await page.evaluate(() => Promise.race([
    window.result,
    new Promise((_, reject) => setTimeout(() => reject(Error("probe timeout")), 10000)),
  ]));
  if (errors.length) throw errors[0];
  console.log({ browser: browser.version(), rectangles, worker });
} finally {
  await browser?.close();
  server.close();
}
