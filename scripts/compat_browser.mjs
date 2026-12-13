// Observe the default reader separately from the two-mode WASM protocol test.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { chromium } from "../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "../examples/web/serve.mjs";
import { sample } from "../examples/web/epub-paint.mjs";

const inputs = JSON.parse(readFileSync(0, "utf8"));
const { cases, expected } = JSON.parse(readFileSync(new URL("./compat.json", import.meta.url)));
const browser = await chromium.launch({ channel: process.env.HEBI_BROWSER });
const { server, url } = await serve();
async function checkImages(page, file) {
  const visits = [], viewport = page.viewportSize();
  async function check(index) {
    await page.waitForFunction(() => document.body.dataset.state === "ready");
    assert.equal(await page.locator("#position").evaluate(el => el.value), index + " / 5");
    const frame = page.frames().find(f => f.url().endsWith("/chapter.html"));
    assert.equal((await frame.locator("body").innerText()).trim(), index === 2 ? "Blue moon" : "");
    const [x, y, w, h] = await frame.locator("img").evaluate(img => {
      const r = img.getBoundingClientRect();
      return [r.left, r.top, r.width, r.height];
    });
    assert.ok(w >= 80 && Math.abs(w - 2 * h) < 1);
    const rgb = await sample(page, [[x + w / 4, y + h / 2], [x + 3 * w / 4, y + h / 2]]);
    assert.deepEqual(rgb, [[240, 40, 16], [16, 96, 224]]);
    visits.push({ index, w, h, rgb });
    return frame;
  }

  async function reopen(index) {
    await page.click("#close");
    await page.setInputFiles("#file", file);
    const frame = await check(index);
    assert.match(await page.textContent("#notice"), /已恢复进度/);
    return frame;
  }
  await check(1);
  await page.click("#more");
  await check(1);
  await page.setViewportSize({ width: 490, height: 760 });
  await page.waitForFunction(() => innerWidth === 490);
  await page.click("#less");
  await check(1);
  assert.ok(visits.at(-1).w < visits[0].w);
  await page.click("#next");
  const text = await check(2);
  await text.locator("p").evaluate(el => {
    const node = el.firstChild;
    getSelection().setBaseAndExtent(node, 0, node, node.length);
  });
  await page.click("#mark");
  await page.waitForFunction(() => document.querySelector("#notice").textContent === "高亮已保存");
  await page.click("#next");
  await check(3);
  await reopen(3);
  await page.click("#next");
  await check(4);
  await reopen(4);
  await page.click("#next");
  await page.waitForFunction(() => document.body.innerText.includes("图片无法解码"));
  await reopen(4);
  await page.click("#prev");
  await check(3);
  await page.click("#prev");
  const restored = await check(2);
  await restored.waitForFunction(() => [...CSS.highlights.get("hebi") ?? []].some(r => r.toString() === "Blue moon"));
  await page.click("#close");
  await page.setViewportSize(viewport);
  return { visits, restoredHighlight: "Blue moon" };
}

async function checkIsolation(page, file) {
  const menu = page.locator("#toc nav button");
  assert.deepEqual(await menu.allTextContents(), ["NCX second", "NCX first", "NCX section", "第 3 页"]);
  async function expect(state, index) {
    await page.waitForFunction(s => document.body.dataset.state === s, state);
    assert.equal(await page.locator("#position").evaluate(el => el.value), index + " / 3");
    if (state === "unavailable") {
      assert.equal(await page.locator("#track iframe").count(), 0);
      assert.ok(await page.isDisabled("#mark"));
      assert.match(await page.textContent("#notice"), /进度未更新/);
    }
  }
  await page.click("#contents");
  await menu.nth(1).click();
  await expect("unavailable", 1);
  await page.getByText("打开章首", { exact: true }).click();
  await expect("ready", 1);
  await page.click("#next");
  await expect("unavailable", 2);
  assert.match(await page.textContent("#unavailable"), /循环引用/);
  await page.getByText("返回目录", { exact: true }).click();
  await menu.nth(2).click();
  await expect("ready", 1);
  await page.click("#next");
  await expect("unavailable", 2);
  await page.getByText("继续下一章", { exact: true }).click();
  await expect("ready", 3);
  await page.click("#prev");
  await expect("unavailable", 2);
  await page.reload();
  await page.setInputFiles("#file", file);
  await expect("ready", 3);
  assert.match(await page.textContent("#notice"), /已恢复进度/);
}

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
    await page.waitForFunction(() => ["ready", "error", "unavailable"].includes(document.body.dataset.state));
    const state = await page.getAttribute("body", "data-state");
    const message = await page.textContent(state === "error" ? "#hint" : "#notice");
    const rejection = test.diagnostic?.stage === "chapter" ? "unavailable" : "error";
    assert.equal(state, test.result === "rejected" ? rejection : "ready", id);
    if (test.status === "recovered") assert.match(message, /兼容模式/);
    if (test.status === "degraded") {
      if (test.diagnostic.stage === "navigation") {
        assert.match(message, /目录/);
        if (id === "bad-link") assert.match(await page.textContent("#toc"), /按阅读顺序/);
        if (id === "isolated-chapters") await checkIsolation(page, file);
      } else assert.match(message, /部分章节资源/);
    }
    if (test.diagnostic?.code === "unsupported_version") assert.match(message, /不支持此文档版本/);
    let images;
    if (id === "image-book") {
      images = await checkImages(page, file);
    } else if (test.result === "xhtml") {
      const frame = page.frames().find(f => f.url().endsWith("/chapter.html"));
      assert.ok(frame, id);
      const text = await frame.locator("body").innerText();
      if (id === "img-only") assert.equal(text.trim(), "");
      else if (cases[id].source === "synthetic") assert.match(text, /Text/);
      else assert.ok(text.trim().length > 0, id);
      if (test.assets === 1) {
        assert.ok(await frame.locator("img").evaluate(e => e.naturalWidth === 1 && e.naturalHeight === 1 &&
          e.src.startsWith("blob:") && e.getBoundingClientRect().width > 0));
      }
    } else if (test.result === "pixels") {
      assert.ok(await page.locator("#page canvas").first().evaluate(c =>
        c.getContext("2d").getImageData(0, 0, c.width, c.height).data.some(v => v !== 255)), id);
    }
    const navigation = id.startsWith("dual-") ? await checkNavigation(page, id, file) : undefined;
    assert.deepEqual(errors, []);
    results.push({ id, state, message, navigation, images });
  }
  console.log(JSON.stringify({ chromium: browser.version(), mode: "default", results }));
} finally {
  await browser.close();
  server.close();
}
