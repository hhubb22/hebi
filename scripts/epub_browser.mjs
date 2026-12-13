// Observe the default reader in a fresh context. Keep reader data out of reports.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { chromium } from "../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "../examples/web/serve.mjs";
import { sample } from "../examples/web/epub-paint.mjs";

const { key, data, pages, toc, missing } = JSON.parse(readFileSync(0, "utf8"));
const file = { name: "sample.epub", mimeType: "application/epub+zip", buffer: Buffer.from(data, "base64") };
const control = key === "lost-cover" || key === "valid";
const last = pages.length - 1;
const counts = { spine: 0, missing, jumps: 0, fragments: 0, reopened: 0 };

async function check(page, url) {
  let errors = 0;
  page.on("pageerror", () => errors++);
  page.setDefaultTimeout(12000);
  await page.addInitScript(() => {
    if (self !== top) addEventListener("message", e => {
      if (e.source === parent && e.data.chapter) window.chapter = e.data.chapter;
    });
  });
  await page.goto(url);

  async function ready(index) {
    await page.waitForFunction(() => ["ready", "error", "unavailable"].includes(document.body.dataset.state));
    assert.equal(await page.getAttribute("body", "data-state"), "ready", "page " + (index + 1));
    assert.equal(await page.textContent("#position"), (index + 1) + " / " + pages.length);
    const frame = page.frames().find(f => f.url().endsWith("/chapter.html"));
    assert.equal(await frame.evaluate(() => chapter.resource), pages[index]);
    return frame;
  }

  async function reopen(index) {
    await page.reload();
    await page.setInputFiles("#file", file);
    const frame = await ready(index);
    assert.match(await page.textContent("#notice"), /已恢复进度/);
    counts.reopened++;
    return frame;
  }

  async function image(frame) {
    const rect = await frame.evaluate(() => {
      const img = document.images[0];
      if (!chapter.imageOnly || !img?.naturalWidth || !img.naturalHeight || !img.src.startsWith("blob:")) return;
      const { x, y, width, height } = img.getBoundingClientRect();
      if (width > 0 && height > 0 && x < innerWidth && y < innerHeight && x + width > 0 && y + height > 0)
        return [x, y, width, height];
    });
    assert.ok(rect);
    if (control) {
      const [x, y, w, h] = rect;
      const colors = await sample(page, [[x + w / 4, y + h / 2], [x + 3 * w / 4, y + h / 2]]);
      assert.deepEqual(colors, [[240, 40, 16], [16, 96, 224]]);
    }
  }

  await page.setInputFiles("#file", file);
  await image(await ready(0));
  if (missing) assert.match(await page.textContent("#notice"), /目录/);
  const menu = page.locator("#toc nav button");
  const extra = pages.flatMap((_, index) => toc.some(t => t.index === index) ? [] : [index]);
  const labels = toc.map(t => t.label).concat(extra.map(i => "第 " + (i + 1) + " 页"));
  assert.deepEqual(await menu.allTextContents(), labels);
  assert.equal(await page.locator("#track article").count(), pages.length);
  assert.ok(await page.isDisabled("#prev"));
  await image(await reopen(0));
  counts.spine++;

  for (let index = 1; index <= last; index++) {
    await page.click("#next");
    const frame = await ready(index);
    if (index === last && key !== "calibre") await image(frame);
    else assert.ok(await frame.evaluate(() => document.body.innerText.trim().length > 0));
    counts.spine++;
  }
  assert.ok(await page.isDisabled("#next"));
  const tail = await reopen(last);
  if (key !== "calibre") await image(tail);
  await page.click("#prev");
  await ready(last - 1);

  async function jump(i) {
    const { index, fragment } = toc[i] ?? { index: extra[i - toc.length] };
    await page.click("#contents");
    await menu.nth(i).click();
    const frame = await ready(index);
    assert.equal(await menu.nth(i).getAttribute("aria-current"), "true");
    if (fragment) {
      // An empty marker targets the next readable text, not the marker's box.
      const visible = await frame.evaluate(id => {
        const target = document.getElementById(id);
        if (!target) return false;
        const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        walker.currentNode = target;
        for (let node = walker.nextNode(); node; node = walker.nextNode()) {
          const offset = node.data.search(/\S/);
          if (offset < 0) continue;
          const range = document.createRange();
          range.setStart(node, offset);
          const start = chapter.focus;
          if (start) {
            const point = new CfiMap(document.documentElement, chapter).project(start);
            if (point.startContainer !== node || point.startOffset !== offset) return false;
          }
          const r = range.getClientRects()[0];
          return r && r.bottom > 0 && r.top < innerHeight;
        }
        return false;
      }, fragment);
      assert.ok(visible, "target " + i);
      counts.fragments++;
    }
    return frame;
  }

  let section;
  for (let i = 0; i < toc.length; i++) {
    const frame = await jump(i);
    counts.jumps++;
    if (section === undefined && toc[i].fragment && await frame.evaluate(() => !!chapter.focus)) {
      const point = await frame.evaluate(() => chapter.focus);
      const restored = await reopen(toc[i].index);
      assert.deepEqual(await restored.evaluate(() => chapter.focus), point);
      section = i;
    }
  }
  assert.ok(section !== undefined);
  if (extra.includes(0)) await image(await jump(toc.length + extra.indexOf(0)));

  const text = key === "calibre" ? 3 : 1;
  const start = toc.findIndex(t => t.index === text);
  const frame = await jump(start >= 0 ? start : toc.length + extra.indexOf(text));
  const selected = await frame.evaluate(control => {
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (control && node.data !== "Blue moon") continue;
      if (node.data.trim().length < 3 || !node.parentElement.checkVisibility()) continue;
      getSelection().setBaseAndExtent(node, 0, node, node.length);
      return node.data;
    }
  }, control);
  assert.ok(selected);
  await page.click("#mark");
  await page.waitForFunction(() => document.querySelector("#notice").textContent === "高亮已保存");
  async function highlight(frame) {
    await frame.waitForFunction(value => [...CSS.highlights.get("hebi") ?? []].some(r =>
      r.toString() === value && r.getClientRects().length), selected);
    return frame.evaluate(value => {
      const range = [...CSS.highlights.get("hebi")].find(r => r.toString() === value);
      return parseFloat(getComputedStyle(range.startContainer.parentElement).fontSize);
    }, selected);
  }
  const before = await highlight(frame);
  assert.equal(await page.textContent("#size"), "23 px");
  await page.click("#more");
  const after = await highlight(await ready(text));
  assert.equal(await page.textContent("#size"), "25 px");
  assert.ok(after > before);
  await highlight(await reopen(text));
  assert.equal(errors, 0);
}

const browser = await chromium.launch({ channel: process.env.HEBI_BROWSER });
const { server, url } = await serve();
try {
  await check(await browser.newPage({ viewport: { width: 1120, height: 780 } }), url);
  console.log(JSON.stringify({ key, ...counts, highlight: true, resized: true, chromium: browser.version() }));
} catch (err) {
  if (key !== "local") throw err;
  const line = Number(err.stack?.match(/epub_browser\.mjs:(\d+):/)?.[1] ?? 0);
  console.log(JSON.stringify({ key, ...counts, failed: true, line }));
  process.exitCode = 1;
} finally {
  await browser.close();
  server.close();
}
