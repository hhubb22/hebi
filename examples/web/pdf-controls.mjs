// Supplemental PDF checks, independent of the 5 books and 20 main anchors.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "./serve.mjs";

const fixtures = new URL("../../tests/fixtures/m1/", import.meta.url);

// Only the public synthetic roles from standard.py enter this host. Keep
// protected data out of the reader's public progress and annotation store.
async function preview({ bytes, owner, revokeFirst }) {
  const worker = new Worker("/book-worker.js", { type: "module" });
  const canvas = document.body.appendChild(document.createElement("canvas"));
  const ctx = canvas.getContext("2d");
  let serial = 0;
  function send(command) {
    const id = ++serial;
    return new Promise((resolve, reject) => {
      worker.onerror = () => reject(Error("preview worker failed"));
      worker.onmessage = ({ data }) => {
        if (data.id !== id || data.error) return reject(Error(`failed: ${command.type}`));
        if (data.pixels && command.type !== "present") return reject(Error("premature delivery"));
        resolve(data);
      };
      worker.postMessage({ id, command }, command.input ? [command.input.buffer] : []);
    });
  }
  try {
    const file = new File([bytes], "control.pdf", { type: "application/pdf" });
    const opened = await send({ type: "openProtected", file });
    const input = new TextEncoder().encode(owner ? "test-owner" : "test-user");
    const unlocked = await send({ type: "unlock", owner, input });
    let edge;
    if (!revokeFirst) {
      const { result, pixels } = await send({ type: "present" });
      canvas.width = result.width;
      canvas.height = result.height;
      ctx.putImageData(new ImageData(new Uint8ClampedArray(pixels.buffer), canvas.width, canvas.height), 0, 0);
      edge = [canvas.width, canvas.height, ...ctx.getImageData(12, 250, 2, 1).data];
    }
    // Mask synchronously, before awaiting teardown on the executor.
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    const revoked = await send({ type: "revoke" });
    const late = await send({ type: "present" });
    const closed = await send({ type: "close" });
    return {
      opened: opened.result,
      unlocked: unlocked.result,
      edge,
      revoked: revoked.result,
      late: late.result,
      delivered: !!late.pixels,
      closed: closed.result,
      masked: ctx.getImageData(0, 0, canvas.width, canvas.height).data.every(v => !v),
    };
  } finally {
    worker.terminate();
    canvas.remove();
  }
}

async function checkAccess(page) {
  const messages = [];
  page.on("console", msg => messages.push(msg.text()));
  for (const name of ["page-r6.pdf", "objects-r6.pdf"]) {
    const bytes = new Uint8Array(readFileSync(new URL(name, fixtures)));
    for (const owner of [false, true]) {
      for (const revokeFirst of [false, true]) {
        const observed = await page.evaluate(preview, { bytes, owner, revokeFirst });
        assert.deepEqual(observed, {
          opened: { locked: true },
          unlocked: { indexed: owner, words: owner ? 2 : 0 },
          edge: revokeFirst ? undefined : [200, 300, 255, 255, 255, 255, 0, 0, 255, 255],
          revoked: { locked: true, words: 0 },
          late: { stale: true },
          delivered: false,
          closed: { closed: true },
          masked: true,
        });
      }
    }
    console.log(`${name}: User display only, Owner index, revoke before/after display: pass`);
  }
  assert.ok(!messages.some(m => /blue|rectangle|test-user|test-owner/i.test(m)));
  assert.deepEqual(await page.evaluate(() => indexedDB.databases()), []);
}

// Compare the actual blue pixels and a real click against the authoring
// coordinates in controls.cropped_page(), without using the worker matrix.
async function geometry(page) {
  const buffer = execFileSync(
    process.platform === "win32" ? "python" : "python3",
    ["-B", "-c", "import controls, sys; sys.stdout.buffer.write(controls.cropped_page())"],
    { cwd: fixtures },
  );
  await page.evaluate(() => {
    window.Worker = class extends Worker {
      constructor(...args) {
        super(...args);
        this.addEventListener("message", ({ data: { result } }) => {
          if (result?.glyphs) window.frameData = result;
          if (result?.point) window.hit = result;
        });
      }
    };
  });
  await page.setInputFiles("#file", { name: "crop.pdf", mimeType: "application/pdf", buffer });
  for (let turn = 0; turn < 4; turn++) {
    if (turn) await page.click("#rotate");
    await page.waitForSelector("body[data-state=ready]");
    const { scale, dpr, bounds, rect, origin, stage } = await page.evaluate(() => {
      const c = document.querySelector("canvas"),
        { width, height } = c;
      const { data } = c.getContext("2d").getImageData(0, 0, width, height);
      let l = width,
        t = height,
        r = 0,
        b = 0;
      for (let i = 0; i < data.length; i += 4) {
        if (data[i] >= 128 || data[i + 2] !== 255) continue;
        const x = (i / 4) % width,
          y = Math.floor(i / 4 / width);
        l = Math.min(l, x);
        t = Math.min(t, y);
        r = Math.max(r, x + 1);
        b = Math.max(b, y + 1);
      }
      window.hit = null;
      const { x, y } = c.getBoundingClientRect();
      const box = document.querySelector("#stage");
      return {
        scale: frameData.scale,
        dpr: frameData.dpr,
        bounds: [l, t, r, b],
        rect: [x, y],
        stage: [Math.min(1000, box.clientWidth), box.clientHeight],
        origin: frameData.glyphs[0].origin,
      };
    });
    assert.equal(dpr, 1.375);
    assert.deepEqual(origin, [32, 160]);
    const [w, h] = turn % 2 ? [203, 284] : [284, 203];
    const fit = Math.min(stage[0] / w, stage[1] / h);
    assert.ok(Math.abs(scale * 1.5 - fit) < 1e-10);
    const s = fit * dpr;
    function project(x, y) {
      const [a, b] = [
        [x - 7, 220 - y],
        [y - 17, x - 7],
        [291 - x, y - 17],
        [220 - y, 291 - x],
      ][turn];
      return [a * s, b * s];
    }
    const [x, y] = project(111, 45),
      [u, v] = project(138, 64);
    const expected = [Math.min(x, u), Math.min(y, v), Math.max(x, u), Math.max(y, v)];
    const raster = Math.max(...bounds.map((n, i) => Math.abs(n - expected[i])));
    const point = project(37, 166);
    const [cx, cy] = point.map((n, i) => Math.round(rect[i] + n / dpr));
    await page.mouse.click(cx, cy);
    await page.waitForFunction(() => window.hit);
    const hit = await page.evaluate(() => window.hit);
    assert.deepEqual(hit.range, { start: 0, end: 1 });
    const error = Math.hypot((hit.point[0] - 37) * s, (hit.point[1] - 166) * s);
    console.log(`${turn * 90}° max edge ${raster.toFixed(3)} px, hit ${error.toFixed(3)} px`);
    assert.ok(raster <= 1 && error <= 1);
  }
  await page.click("#close");
}

const browser = await chromium.launch({ channel: process.env.HEBI_BROWSER });
const { server, url } = await serve();
try {
  const page = await browser.newPage({ deviceScaleFactor: 1.375 });
  page.setDefaultTimeout(10000);
  await page.goto(url);
  await checkAccess(page);
  await geometry(page);
} finally {
  await browser.close();
  server.close();
}
