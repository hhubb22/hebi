// Supplemental small-file probe. Linear memory capacity is an upper bound on
// live WASM heap usage, not the allocator's peak or the renderer process RSS.
import assert from "node:assert/strict";
import { basename, join } from "node:path";
import { readFileSync } from "node:fs";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "./serve.mjs";

const folder = process.argv[2];
assert.ok(folder, "usage: node examples/web/memory.mjs PREPARED_DIRECTORY");
const books = JSON.parse(readFileSync(join(folder, "requests.json")));
const rtl = books.find(r => r.case === "rtl").path;
assert.equal(basename(rtl), rtl);
const browser = await chromium.launch({ channel: process.env.HEBI_BROWSER });
const service = await serve();
try {
  for (const file of [rtl, "race.pdf"]) {
    const context = await browser.newContext({ viewport: { width: 1120, height: 780 } });
    const page = await context.newPage();
    // Attach a read-only counter in the test worker, leaving the binary intact.
    await context.route(service.url + "/book-worker.js", async route => {
      const response = await route.fetch();
      const body = await response.text() + "\nself.capacity = () => api.memory.buffer.byteLength;";
      await route.fulfill({ response, body });
    });
    await page.goto(service.url);
    const worker = page.waitForEvent("worker");
    await page.setInputFiles("#file", join(folder, file));
    const capacity = [];
    const sequence = file === rtl ? [1, 2, 3, 4] : [1, 2, 3, 2];
    for (const [i, expected] of sequence.entries()) {
      if (i) await page.click(expected > sequence[i - 1] ? "#next" : "#prev");
      await page.waitForFunction(n => document.body.dataset.state === "ready" &&
        parseInt(document.querySelector("#position").value) === n, expected);
      capacity.push(await (await worker).evaluate(() => self.capacity()));
    }
    assert.ok(capacity.every((n, i) => n > 0 && (!i || n >= capacity[i-1])));
    console.log(JSON.stringify({ file, browser: browser.version(), sequence, capacity }));
    await context.close();
  }
} finally {
  await browser.close();
  service.server.close();
}
