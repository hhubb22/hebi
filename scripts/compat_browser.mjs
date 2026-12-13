// Observe the default reader separately from the two-mode WASM protocol test.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { chromium } from "../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "../examples/web/serve.mjs";

const inputs = JSON.parse(readFileSync(0, "utf8"));
const { cases, expected } = JSON.parse(readFileSync(new URL("./compat.json", import.meta.url)));
const browser = await chromium.launch({ channel: process.env.HEBI_BROWSER });
const { server, url } = await serve();
async function checkNavigation(page, id, file) {
  const ncx = id === "dual-epub2";
  const menu = page.locator("#toc nav button");
  const labels = await menu.allTextContents();
  assert.deepEqual(labels, ncx ? ["NCX second", "NCX first", "NCX section", "第 3 页"]
                               : ["NAV first", "NAV second", "第 3 页"]);
  assert.equal(await page.locator("article").count(), 3);
  const visits = [];
  async function check(index, text) {
    await page.waitForFunction(() => document.body.dataset.state === "ready");
    assert.equal(await page.locator("#position").evaluate(el => el.value), index + " / 3");
    const frame = page.frames().find(f => f.url().endsWith("/chapter.html"));
    assert.ok((await frame.locator("body").innerText()).includes(text));
    visits.push(index);
    return frame;
  }
  async function jump(i) {
    await page.click("#contents");
    await menu.nth(i).click();
  }
  await check(1, "Text start");
  await jump(ncx ? 0 : 1);
  await check(2, "Text chapter B");
  await page.click("#next");
  await check(3, "Text start");
  await page.reload();
  await page.setInputFiles("#file", file);
  await check(3, "Text start");
  assert.match(await page.textContent("#notice"), /已恢复进度/);
  await page.click("#prev");
  await check(2, "Text chapter B");
  await jump(ncx ? 1 : 0);
  const top = await check(1, "Text start");
  assert.ok(await top.locator("#s2").evaluate(el => el.getBoundingClientRect().top > innerHeight));
  if (ncx) {
    await jump(2);
    for (const reopen of [false, true]) {
      if (reopen) {
        await page.reload();
        await page.setInputFiles("#file", file);
      }
      const frame = await check(1, "Text section");
      assert.ok(await frame.locator("#s2").evaluate(el => {
        const rect = el.getBoundingClientRect();
        return rect.top >= 0 && rect.bottom <= innerHeight && scrollY > 0;
      }));
      assert.equal(await page.textContent("#toc [aria-current]"), "NCX section");
      if (reopen) assert.match(await page.textContent("#notice"), /已恢复进度/);
    }
  }
  return { labels, visits };
}

try {
  const page = await browser.newPage();
  page.setDefaultTimeout(10000);
  const errors = [], results = [];
  page.on("pageerror", error => errors.push(error.message));
  for (const { id, data } of inputs) {
    const test = expected[cases[id].compatible];
    const pdf = cases[id].version.startsWith("PDF");
    await page.goto(url);
    const file = {
      name: id + (pdf ? ".pdf" : ".epub"),
      mimeType: pdf ? "application/pdf" : "application/epub+zip",
      buffer: Buffer.from(data, "base64"),
    };
    await page.setInputFiles("#file", file);
    await page.waitForFunction(() => ["ready", "error"].includes(document.body.dataset.state));
    const state = await page.getAttribute("body", "data-state");
    const message = await page.textContent(state === "ready" ? "#notice" : "#hint");
    assert.equal(state, test.result === "rejected" ? "error" : "ready", id);
    if (test.status === "recovered") assert.match(message, /兼容模式/);
    if (test.status === "degraded") assert.match(message, /部分章节资源/);
    if (test.diagnostic?.code === "unsupported_version") assert.match(message, /不支持此文档版本/);
    if (test.result === "xhtml") {
      const frame = page.frames().find(f => f.url().endsWith("/chapter.html"));
      assert.ok(frame, id);
      const text = await frame.locator("body").innerText();
      assert.ok(text.trim().length > 0, id);
      if (cases[id].source === "synthetic") assert.match(text, /Text/);
      if (id === "img-text") assert.ok(await frame.locator("img").evaluate(e => e.naturalWidth === 1));
    } else if (test.result === "pixels") {
      assert.ok(await page.locator("#page canvas").first().evaluate(c =>
        c.getContext("2d").getImageData(0, 0, c.width, c.height).data.some(v => v !== 255)), id);
    }
    const navigation = id.startsWith("dual-") ? await checkNavigation(page, id, file) : undefined;
    assert.deepEqual(errors, []);
    results.push({ id, state, message, navigation });
  }
  console.log(JSON.stringify({ chromium: browser.version(), mode: "default", results }));
} finally {
  await browser.close();
  server.close();
}
