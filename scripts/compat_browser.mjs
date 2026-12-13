// Observe the default reader separately from the two-mode WASM protocol test.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { chromium } from "../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "../examples/web/serve.mjs";

const inputs = JSON.parse(readFileSync(0, "utf8"));
const { cases, expected } = JSON.parse(readFileSync(new URL("./compat.json", import.meta.url)));
const browser = await chromium.launch({ channel: process.env.HEBI_BROWSER });
const { server, url } = await serve();
try {
  const page = await browser.newPage();
  page.setDefaultTimeout(10000);
  const errors = [], results = [];
  page.on("pageerror", error => errors.push(error.message));
  for (const { id, data } of inputs) {
    const test = expected[cases[id].compatible];
    const pdf = cases[id].version.startsWith("PDF");
    await page.goto(url);
    await page.setInputFiles("#file", {
      name: id + (pdf ? ".pdf" : ".epub"),
      mimeType: pdf ? "application/pdf" : "application/epub+zip",
      buffer: Buffer.from(data, "base64"),
    });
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
    assert.deepEqual(errors, []);
    results.push({ id, state, message });
  }
  console.log(JSON.stringify({ chromium: browser.version(), mode: "default", results }));
} finally {
  await browser.close();
  server.close();
}
