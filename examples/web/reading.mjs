// Playwright driver for scripts/verify_m1.py. Observe actual worker replies,
// mounted DOM ranges and Canvas pixels without exposing a test API in the host.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "./serve.mjs";
import { epub } from "./epub.mjs";

const request = JSON.parse(readFileSync(0, "utf8"));
const { targets, path } = request;
const sha = data => createHash("sha256").update(data).digest("hex");
const sha256 = sha(readFileSync(path));
const viewport = { width: 1120, height: 780 };
const hits = {};
let page, url, firstPaintMs;

function observe() {
  if (self !== top) {
    addEventListener("securitypolicyviolation", e => { throw Error(`chapter CSP: ${e.violatedDirective}`); });
    addEventListener("message", e => {
      if (e.data.chapter) {
        if (origin !== "null" || e.source !== parent) throw Error("unisolated chapter");
        window.chapter = e.data.chapter;
        window.assetBytes = e.data.bytes;
      }
    });
    return;
  }
  window.trace = { closed: [], terminated: 0, confirmed: 0 };
  window.Worker = class extends Worker {
    constructor(...args) {
      super(...args);
      trace.worker = this;
      this.addEventListener("message", ({ data: { result, error, id } }) => {
        if (error) trace.error = error;
        if (id === "close") trace.closed.push(result.reserved);
        if (result?.glyphs) trace.pdf = result;
        if (result?.marks) trace.marks = result.marks;
        if (result?.range !== undefined) trace.lookup = result;
        if (result?.saved !== undefined) {
          trace.confirmed++;
          trace.firstPaintMs ??= performance.now() - trace.started;
        }
      });
    }
    postMessage(message, ...args) {
      if (message.command.type === "open") trace.started = performance.now();
      super.postMessage(message, ...args);
    }
    terminate() { trace.terminated++; super.terminate(); }
  };
  window.MessageChannel = class extends MessageChannel {
    constructor() { super(); trace.port = this.port1; }
  };
}

async function capture(name, cdp) {
  const dir = process.env.HEBI_SCREENSHOTS;
  // Playwright's screenshot can reset an emulated viewport during capture.
  const png = cdp ? Buffer.from((await cdp.send("Page.captureScreenshot")).data, "base64") : await page.screenshot();
  if (dir) writeFileSync(join(dir, `${request.case}-${name}.png`), png);
  return sha(png);
}

async function ready() {
  await page.waitForFunction(() => ["ready", "error"].includes(document.body.dataset.state));
  assert.equal(await page.getAttribute("body", "data-state"), "ready", await page.evaluate(() => trace.error));
}

async function open() {
  await page.setInputFiles("#file", path);
  await ready();
  firstPaintMs ??= await page.evaluate(() => trace.firstPaintMs);
}

async function turn(action) {
  if (action.startsWith("toc:")) {
    await page.click("#contents");
    await page.locator("#toc button").nth(Number(action.split(":")[1]) - 1).click();
  } else await page.click(action === "previous" ? "#prev" : "#" + action);
  await ready();
}

async function close() {
  const count = await page.evaluate(() => trace.closed.length);
  await page.click("#close");
  await page.waitForFunction(n => trace.closed.length > n, count);
  assert.equal(await page.evaluate(() => trace.closed.at(-1)), 0);
}

async function save(count = 1) {
  await page.click("#mark");
  await page.waitForFunction(() => document.querySelector("#notice").textContent === "高亮已保存");
  assert.equal(await page.textContent("#stats"), `${count} 条高亮`);
}

const chapter = () => page.frames().find(f => f.url().endsWith("/chapter.html"));
const position = () => page.evaluate(() => parseInt(document.querySelector("#position").value));

async function lifecycle() {
  const first = page;
  page = await first.context().newPage();
  await page.goto(url);
  await open();
  assert.equal(await position(), 3);
  // Both tabs start with all five anchors. Race one additional note.
  const paragraph = () => chapter().evaluate(() => {
    const node = document.querySelector("p").firstChild;
    getSelection().setBaseAndExtent(node, 0, node, node.length);
  });
  const second = page;
  page = first;
  await turn("previous");
  await paragraph();
  await save(targets.length + 1);
  page = second;
  await turn("previous");
  await paragraph();
  await page.click("#mark");
  await page.waitForSelector("body[data-state=conflict]");
  await capture("conflict");
  await close();
  await page.close();
  page = first;
  await page.evaluate(() => {
    const old = trace.port.onmessage;
    document.querySelector("#next").click();
    old({ data: { type: "key", key: "ArrowRight" } });
    old({ data: { type: "selection", range: trace.marks[0] } });
  });
  await ready();
  assert.equal(await position(), 3);
  assert.ok(await page.isDisabled("#mark"));
  await page.evaluate(() => {
    document.querySelector("#next").click();
    document.querySelector("#close").click();
  });
  await page.waitForFunction(() => trace.closed.length === 1 && trace.terminated === 1);
  assert.equal(await page.evaluate(() => trace.closed[0]), 0);
  await open();
  assert.equal(await position(), 2);
  assert.equal(await page.textContent("#stats"), `${targets.length + 1} 条高亮`);
  await page.evaluate(() => {
    document.querySelector("#next").click();
    trace.worker.terminate();
    trace.worker.dispatchEvent(new ErrorEvent("error"));
  });
  assert.equal(await page.getAttribute("body", "data-state"), "error");
  await open();
  assert.equal(await position(), 2);
}

async function keyboardGuards() {
  const format = await page.getAttribute("body", "data-format");
  const start = await position();
  const total = await page.evaluate(() => Number(document.querySelector("#position").value.split("/")[1]));
  const rtl = await page.evaluate(() => document.querySelector("#turn").dir === "rtl");
  const forward = rtl ? "ArrowLeft" : "ArrowRight";
  const backward = rtl ? "ArrowRight" : "ArrowLeft";
  const stepKey = start < total ? forward : start > 1 ? backward : null;

  if (format === "epub") {
    const frame = chapter();
    await frame.locator("body").click({ position: { x: 2, y: 2 } });
    for (const modifier of ["Alt", "Shift", "Control", "Meta"]) {
      for (const arrow of ["ArrowLeft", "ArrowRight"]) {
        await page.keyboard.press(`${modifier}+${arrow}`);
        await page.waitForTimeout(30);
        assert.equal(await position(), start, `EPUB ${modifier}+${arrow} should not turn page`);
      }
    }
    if (stepKey) {
      // Non-collapsed selection inside the EPUB iframe must suppress arrow page turns.
      const selected = await frame.evaluate(() => {
        const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        let node;
        while ((node = walker.nextNode())) {
          if (node.data.trim().length >= 2) {
            getSelection().setBaseAndExtent(node, 0, node, Math.min(2, node.data.length));
            return !getSelection().isCollapsed;
          }
        }
        return false;
      });
      if (selected) {
        await page.keyboard.press(stepKey);
        await page.waitForTimeout(50);
        assert.equal(await position(), start, "EPUB arrow with active selection should not turn page");
        await frame.evaluate(() => getSelection().removeAllRanges());
      }
      await frame.locator("body").click({ position: { x: 2, y: 2 } });
      await page.keyboard.press(stepKey);
      await page.waitForFunction(n => parseInt(document.querySelector("#position").value) !== n, start);
      await ready();
      const next = await position();
      assert.notEqual(next, start);
      await chapter().locator("body").click({ position: { x: 2, y: 2 } });
      await page.keyboard.press(stepKey === forward ? backward : forward);
      await page.waitForFunction(n => parseInt(document.querySelector("#position").value) === n, start);
      await ready();
    }
  } else {
    const query = await page.locator("#query").boundingBox();
    assert.ok(query.width >= 24 && query.height >= 24, `PDF #query below 24x24: ${JSON.stringify(query)}`);
    for (const modifier of ["Alt", "Shift", "Control", "Meta"]) {
      for (const arrow of ["ArrowLeft", "ArrowRight"]) {
        await page.keyboard.press(`${modifier}+${arrow}`);
        await page.waitForTimeout(30);
        assert.equal(await position(), start, `PDF ${modifier}+${arrow} should not turn page`);
      }
    }
    if (stepKey) {
      await page.keyboard.press(stepKey);
      await page.waitForFunction(n => parseInt(document.querySelector("#position").value) !== n, start);
      await ready();
      await page.keyboard.press(stepKey === forward ? backward : forward);
      await page.waitForFunction(n => parseInt(document.querySelector("#position").value) === n, start);
      await ready();
    }
  }

  await page.click("#contents");
  assert.ok(await page.isVisible("#toc"));
  await page.keyboard.press("Escape");
  assert.ok(await page.isHidden("#toc"));
}

assert.equal(request.host, "web");
assert.ok(["rtl", "writing", "orientation", "font", "mini", "fxl", "idpf", "idpf-bis",
  "simple", "offset", "incremental", "annotation", "utf8", "multipage"].includes(request.case));
const browser = await chromium.launch({ channel: process.env.HEBI_BROWSER });
const service = await serve();
url = service.url;
try {
  const context = await browser.newContext({ viewport });
  context.setDefaultTimeout(10000);
  const errors = [];
  context.on("weberror", e => errors.push(e.error().message));
  await context.addInitScript(observe);
  page = await context.newPage();
  await page.goto(url);
  assert.ok(await page.isHidden("#reader"));
  await capture("open");
  await page.setInputFiles("#file", { name: "bad.pdf", mimeType: "application/pdf", buffer: Buffer.from("%PDF-") });
  await page.waitForSelector("body[data-state=error]");
  await capture("error");
  await page.reload();
  await open();
  const metrics = await page.evaluate(() => ({ viewport: [innerWidth, innerHeight], dpr: devicePixelRatio }));
  const { screen, operation, frameSha256, evidence, font } = path.endsWith(".epub")
    ? await epub({ page, request, turn, open, save, ready, capture, hits, chapter, position })
    : await (await import("./pdf.mjs")).pdf({ page, request, turn, open, close, save, ready, capture, hits });
  if (request.case === "rtl") await lifecycle();
  await keyboardGuards();
  await close();
  assert.deepEqual(errors, []);
  assert.equal(sha(readFileSync(path)), sha256);
  const build = createHash("sha256");
  for (const asset of ["index.html", "book.js", "book-worker.js", "book.css", "chapter.html", "chapter.js",
    "cfi-map.js", "sidecar.js", "../../target/wasm32-unknown-unknown/release/examples/web_reader.wasm"])
    build.update(readFileSync(new URL(asset, import.meta.url)));
  console.log(JSON.stringify({ host: "web", case: request.case, sha256, status: "pass", kind: "reading",
    build: build.digest("hex"), frameSha256, firstPaintMs, config: { platform: process.platform,
      backend: `${process.env.HEBI_BROWSER || "chromium"} ${browser.version()}`, permissions: "public",
      input: "local file", font: font ?? "Helvetica substitute", color: "sRGB", ...metrics },
    screen, operation, hits, evidence }));
} finally {
  await browser.close();
  service.server.close();
}
