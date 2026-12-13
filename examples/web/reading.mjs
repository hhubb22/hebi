// Playwright driver for scripts/verify_m1.py. Observe actual worker replies,
// mounted DOM ranges and Canvas pixels without exposing a test API in the host.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "./serve.mjs";

const request = JSON.parse(readFileSync(0, "utf8"));
const { targets, actions, path } = request;
const sha = data => createHash("sha256").update(data).digest("hex");
const sha256 = sha(readFileSync(path));
const viewport = { width: 1120, height: 780 };
const hits = {};
let page, url, frameSha256, firstPaintMs;

function observe() {
  if (self !== top) {
    addEventListener("message", e => {
      if (e.data.chapter) window.chapter = e.data.chapter;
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

async function select(target) {
  return chapter().evaluate(target => {
    const map = new CfiMap(document.documentElement, window.chapter);
    const point = (path, bias) => ({ occurrence: chapter.occurrence, resource: chapter.resource,
      unit: "Utf16CodeUnit", node_path: path.slice(0, -1), offset: path.at(-1), bias });
    const range = map.project(point(target.start, "After"), point(target.end, "Before"));
    const selection = getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    const { start, end } = map.read(selection.getRangeAt(0));
    // Independently recover the first letter from the laid-out text.
    const first = range.cloneRange();
    first.setEnd(first.startContainer, first.startOffset + 1);
    const { x, y, width, height } = first.getBoundingClientRect();
    const hit = map.hit(x + .2 * width, y + height / 2);
    if (!width || !height || hit?.start?.offset !== start.offset ||
        String(hit.start.node_path) !== String(start.node_path)) throw Error("caret missed selected text");
    return { occurrence: start.occurrence, start: [...start.node_path, start.offset],
      end: [...end.node_path, end.offset], text: selection.toString().replace(/\n+/g, "\n") };
  }, target);
}

async function lateFont() {
  const font = readFileSync(new URL("../../assets/fonts/LiberationSans-Regular.ttf", import.meta.url));
  await chapter().evaluate(async base64 => {
    const range = document.createRange();
    range.selectNodeContents(document.querySelector("p"));
    const before = range.getBoundingClientRect().width;
    document.body.style.fontFamily = "Late, monospace";
    const face = new FontFace("Late", Uint8Array.from(atob(base64), c => c.charCodeAt(0)));
    document.fonts.add(await face.load());
    await document.fonts.ready;
    if (range.getBoundingClientRect().width === before) throw Error("font did not reflow");
  }, font.toString("base64"));
}

async function highlightText() {
  const frame = chapter();
  await frame.waitForFunction(() => CSS.highlights.get("hebi")?.size === 1);
  return frame.evaluate(() => [...CSS.highlights.get("hebi")][0].toString());
}

async function epub() {
  const rtl = request.case === "rtl";
  if (rtl) await turn("toc:1");
  const pages = [await position()];
  const screen = rtl ? {
    slotsLeftToRight: await page.$$eval("article", slots => slots.map((s, i) => [s.getBoundingClientRect().x, i + 1])
      .sort(([a], [b]) => a - b).map(([, n]) => n)),
    textAxis: await chapter().evaluate(() => getComputedStyle(document.body).writingMode.split("-")[0]),
  } : await chapter().evaluate(() => ({ text: document.body.innerText.trim(), emphasis: document.querySelector("em").innerText }));
  assert.ok(await page.isDisabled("#prev"));
  for (const action of actions) {
    if (action === "select:paragraph") break;
    await turn(action);
    pages.push(await position());
    if (pages.length === 4) assert.ok(await page.isDisabled("#next"));
  }
  const tocTarget = await chapter().evaluate(() => chapter.resource);
  const operation = rtl ? { pages, tocTarget } : { tocTarget, selected: await chapter().evaluate(() => {
    getSelection().selectAllChildren(document.querySelector("p"));
    return getSelection().toString();
  }) };
  const savedPage = await position();
  const target = targets.find(t => t.occurrence === savedPage - 1);
  const saved = await select(target);
  await save();
  assert.equal(await highlightText(), saved.text);
  frameSha256 = await capture("saved");

  for (const phase of request.phases) {
    if (phase === "fontSize") {
      const size = () => chapter().evaluate(() => parseFloat(getComputedStyle(document.body).fontSize));
      const initial = await size();
      await turn("more");
      assert.ok(await size() > initial);
    }
    if (phase === "viewport") {
      const confirms = await page.evaluate(() => trace.confirmed);
      await page.setViewportSize({ width: 470, height: 820 });
      await page.waitForFunction(n => trace.confirmed > n, confirms);
      await ready();
    }
    if (phase === "reopen") {
      await page.reload();
      await open();
      assert.equal(await position(), savedPage);
      assert.equal(await page.textContent("#stats"), "1 条高亮");
      assert.equal(await page.textContent("#notice"), "已恢复进度");
      await capture("reopen");
    }
    assert.equal(await highlightText(), saved.text);
    hits[phase] = [];
    for (const t of targets) {
      if (await position() !== t.occurrence + 1) await turn(`toc:${t.occurrence + 1}`);
      if (phase === "fontLoad" && hits[phase].at(-1)?.occurrence !== t.occurrence) await lateFont();
      hits[phase].push(await select(t));
    }
    await turn(`toc:${savedPage}`);
  }
  if (rtl) await lifecycle();
  return { screen, operation };
}

async function lifecycle() {
  const first = page;
  page = await first.context().newPage();
  await page.goto(url);
  await open();
  assert.equal(await position(), 3);
  // Both tabs start with the same journal head. Create a second note in
  // the first tab before trying to create it from the stale tab.
  const second = page;
  page = first;
  await turn("previous");
  await select(targets[1]);
  await save(2);
  page = second;
  await turn("previous");
  await select(targets[1]);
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
  });
  await ready();
  assert.equal(await position(), 3);
  await page.evaluate(() => {
    document.querySelector("#next").click();
    document.querySelector("#close").click();
  });
  await page.waitForFunction(() => trace.closed.length === 1 && trace.terminated === 1);
  assert.equal(await page.evaluate(() => trace.closed[0]), 0);
  await open();
  assert.equal(await position(), 2);
  assert.equal(await page.textContent("#stats"), "2 条高亮");
  await page.evaluate(() => {
    document.querySelector("#next").click();
    trace.worker.terminate();
    trace.worker.dispatchEvent(new ErrorEvent("error"));
  });
  assert.equal(await page.getAttribute("body", "data-state"), "error");
  await open();
  assert.equal(await position(), 2);
}

async function pdfFrame() {
  return page.evaluate(() => {
    const canvas = document.querySelector("canvas");
    const { width, height } = canvas;
    const pixels = canvas.getContext("2d").getImageData(0, 0, width, height).data;
    if (!pixels.some(v => v < 128)) throw Error("blank canvas");
    return trace.pdf;
  });
}

async function clickGlyph(glyph) {
  const { x, y } = await page.evaluate(g => {
    const canvas = document.querySelector("canvas"), r = canvas.getBoundingClientRect();
    const [a, , b] = g.quad;
    trace.lookup = null;
    return { x: r.left + (a[0] + b[0]) / 2 * r.width / canvas.width,
      y: r.top + (a[1] + b[1]) / 2 * r.height / canvas.height };
  }, glyph);
  await page.mouse.click(x, y);
  await page.waitForFunction(() => trace.lookup);
  return page.evaluate(() => trace.lookup.range.start);
}

const text = glyphs => glyphs.map(g => g.char).join("");
async function readPdf(target) {
  const { glyphs, page: object } = await pdfFrame();
  const find = index => glyphs.find(g => g.index === index && g.stream === target.stream);
  const start = await clickGlyph(find(target.glyphs[0]));
  const end = await clickGlyph(find(target.glyphs[1] - 1));
  const first = glyphs[start], last = glyphs[end];
  return { page: object, stream: first.stream, glyphs: [first.index, last.index + 1],
    origin: first.origin.map(n => Number(n.toFixed(3))), text: text(glyphs.slice(start, end + 1)) };
}

async function query(value) {
  await page.fill("#query", value);
  await page.evaluate(() => { trace.lookup = null; });
  await page.press("#query", "Enter");
  await page.waitForFunction(() => trace.lookup);
  const { start, end } = await page.evaluate(() => trace.lookup.range);
  return text((await pdfFrame()).glyphs.slice(start, end));
}

async function checkOverlay(value, selected) {
  const { marked, enabled } = await page.evaluate(() => {
    const ctx = document.querySelector("#overlay").getContext("2d");
    const marked = trace.pdf.glyphs.filter(({ quad: [a, , b] }) =>
      ctx.getImageData((a[0] + b[0]) / 2, (a[1] + b[1]) / 2, 1, 1).data[3] > 0);
    return { marked, enabled: !document.querySelector("#mark").disabled };
  });
  assert.equal(enabled, selected);
  assert.equal(text(marked).replaceAll(" ", ""), value.replaceAll(" ", ""));
}

async function pdf() {
  const one = request.case === "offset";
  const first = await pdfFrame();
  assert.ok(await page.isDisabled("#prev"));
  const texts = [text(first.glyphs)], pageObjects = [first.page];
  let operation;
  if (one) {
    assert.ok(await page.isDisabled("#next"));
    assert.deepEqual([first.header, first.startxref], [656, 4248]);
    operation = { physicalXref: first.physicalXref, selection: await query(actions[0].slice(7)) };
    await save();
  } else {
    for (const action of actions) {
      await turn(action);
      assert.ok(await page.isDisabled(action === "next" ? "#next" : "#prev"));
      const current = await pdfFrame();
      pageObjects.push(current.page);
      texts.push(text(current.glyphs));
    }
    operation = { pageObjects };
  }
  frameSha256 = await capture("saved");
  for (const phase of request.phases) {
    if (phase === "zoom") {
      await turn("more");
      assert.ok((await pdfFrame()).width > first.width);
    }
    if (phase === "rotate") {
      await turn("rotate");
      const rotated = await pdfFrame();
      assert.ok(rotated.width < rotated.height);
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("Emulation.setDeviceMetricsOverride", { width: 960, height: 720, deviceScaleFactor: 2, mobile: false });
      await page.waitForFunction(() => trace.pdf.dpr === 2);
      await ready();
      assert.ok((await pdfFrame()).height > rotated.height);
      await capture("rotate", cdp);
      assert.equal(await page.evaluate(() => devicePixelRatio), 2);
    }
    if (phase === "reopen") {
      await close();
      await page.reload();
      await open();
      assert.equal(await page.textContent("#notice"), "已恢复进度");
      if (one) assert.equal(await page.textContent("#stats"), "1 条高亮");
    }
    if (one) await checkOverlay(operation.selection, phase === "zoom" || phase === "rotate");
    hits[phase] = [];
    for (const t of targets) {
      if (t.page !== (await pdfFrame()).page) await turn("next");
      hits[phase].push(await readPdf(t));
    }
    if (one) assert.equal(await query(operation.selection), operation.selection);
    else await turn("previous");
  }
  await page.evaluate(() => {
    for (const id of ["rotate", "more", "rotate"]) document.getElementById(id).click();
  });
  await ready();
  const latest = await pdfFrame();
  assert.ok(latest.width > latest.height && latest.glyphs[0].quad[0][0] > latest.width / 2);
  if (one) {
    await checkOverlay(operation.selection, true);
    await page.setViewportSize({ width: 360, height: 720 });
    await page.waitForFunction(() => innerWidth === 360 && document.querySelector("canvas").clientWidth < 600);
    await ready();
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await checkOverlay(operation.selection, true);
  }
  return { screen: one ? { text: texts[0] } : { texts }, operation };
}

assert.equal(request.host, "web");
assert.ok(["rtl", "mini", "offset", "multipage"].includes(request.case));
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
  const isEpub = path.endsWith(".epub");
  const result = isEpub ? await epub() : await pdf();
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
      input: "local file", font: isEpub ? "serif + Liberation Sans" : "Helvetica substitute",
      color: "sRGB", viewport: Object.values(viewport), dpr: 1 }, ...result, hits }));
} finally {
  await browser.close();
  service.server.close();
}
