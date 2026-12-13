// Exercise the unmodified reader, including its real WASM worker and IndexedDB.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "./serve.mjs";

function pdf(control) {
  const buffer = execFileSync(process.platform === "win32" ? "python" : "python3",
    ["-B", "-c", `import controls, sys; sys.stdout.buffer.write(controls.${control}())`],
    { cwd: new URL("../../tests/fixtures/m1/", import.meta.url) });
  return { name: "race.pdf", mimeType: "application/pdf", buffer };
}
const book = pdf("three_pages"), replacement = pdf("two_pages");
const events = [];
let peer;
function record(tab, ...event) {
  events.push([tab === peer ? "peer" : "owner", ...event]);
}

// Gates keep the original command or callback, including the original worker
// and frame. In particular, never simulate a successful display or save.
function observe() {
  const r = window.race = { gates: {}, held: {}, closed: [], terminated: 0, buffers: 0,
    hits: 0, clicks: 0, stale: [], renders: 0 };
  const canvas = () => document.querySelector("#page canvas");
  document.addEventListener("click", e => { if (e.target === canvas()) r.clicks++; }, true);
  function pass(key, action) {
    const name = r.gates[key];
    if (!name) return action();
    traceRace("hold", name);
    delete r.gates[key];
    r.held[name] = action;
  }
  window.Worker = class extends Worker {
    commands = new Map();
    postMessage(message, ...args) {
      const { id, command: { type, frame, index, layout } } = message;
      if (type === "render") {
        r.renders++;
        traceRace("render", frame, index + 1, layout.rotation, layout.zoom);
      }
      if (type === "hit") r.hits++;
      pass(`send:${type}`, () => {
        this.commands.set(id, { type, frame });
        super.postMessage(message, ...args);
      });
    }
    set onmessage(handler) {
      super.onmessage = event => {
        const { id, result, pixels, error, transaction } = event.data;
        if (transaction) {
          traceRace("transaction", transaction);
          r.transaction = transaction;
          return;
        }
        const { type, frame } = this.commands.get(id);
        this.commands.delete(id);
        if (error) {
          r.failed = true;
          traceRace("error", type);
          return handler.call(this, event);
        }
        if (type === "close") {
          r.closed.push(result.reserved);
          traceRace("close", result.reserved);
        }
        if (type === "confirm") traceRace("confirm", frame, result.stale ? "stale" : result.saved ? "saved" : "fenced");
        if (type === "highlight") traceRace("highlight", frame, result.existing ? "existing" : result.conflict ? "conflict" : "saved");
        if (result?.stale) r.stale.push(frame);
        if (pixels?.length) r.buffers++;
        pass(`reply:${type}`, () => {
          const previous = canvas();
          handler.call(this, event);
          if (pixels?.length) {
            r.buffers--;
            if (canvas() !== previous) {
              const { width, height } = canvas();
              const actual = canvas().getContext("2d").getImageData(0, 0, width, height).data;
              if (actual.length !== pixels.length || !actual.some(v => v < 128) ||
                  !actual.every((v, i) => v === pixels[i])) throw Error("wrong rendered pixels");
              r.pdf = { ...result, frame };
            }
          }
          if (type === "hit" || type === "query") r.lookup = { frame, range: result.range };
        });
      };
    }
    terminate() { r.terminated++; super.terminate(); }
  };

  // Inspect only this public fixture. Never write a decoded journal back to IDB.
  r.journals = async () => {
    const { openSidecars } = await import("/sidecar.js");
    const db = await openSidecars("hebi-local");
    const images = await new Promise((resolve, reject) => {
      const get = db.transaction("journals").objectStore("journals").getAll();
      get.onsuccess = () => resolve(get.result);
      get.onerror = () => reject(get.error);
    });
    db.close();
    return images.map(bytes => {
      const decoder = new TextDecoder();
      if (decoder.decode(bytes.slice(0, 4)) !== "HSC1") throw Error("unexpected image");
      return JSON.parse(decoder.decode(bytes.subarray(36)));
    });
  };
}

const gate = (tab, key, name) => tab.evaluate(([key, name]) => { race.gates[key] = name; }, [key, name]);
const held = (tab, name) => tab.waitForFunction(name => name in race.held, name);
const release = (tab, name, mode) => tab.evaluate(([name, mode]) => {
  traceRace(mode ?? "release", name);
  if (mode !== "drop") race.held[name]();
  if (mode !== "keep") delete race.held[name];
}, [name, mode]);

async function ready(tab, position, count) {
  await tab.waitForFunction(() => race.failed || document.body.dataset.state === "ready");
  assert.equal(await tab.evaluate(() => race.failed), undefined);
  assert.equal(await tab.textContent("#position"), position);
  assert.equal(await tab.textContent("#stats"), `${count} 条高亮`);
}

async function inspect(tab) {
  return tab.evaluate(() => {
    const { glyphs, page, width, height, frame } = race.pdf;
    const ctx = document.querySelector("#overlay").getContext("2d");
    const paint = glyphs.map(({ quad: [a, , b] }) => {
      const [red, , , alpha] = ctx.getImageData((a[0] + b[0]) / 2, (a[1] + b[1]) / 2, 1, 1).data;
      return !alpha ? " " : red === 255 ? "M" : "S";
    }).join("").trimEnd();
    const count = parseInt(document.querySelector("#stats").textContent);
    return { page, frame, width, height, paint, count, stream: glyphs[0].stream,
      text: glyphs.map(g => g.char).join(""), selectable: !document.querySelector("#mark").disabled };
  });
}

async function screen(tab, page, paint = "") {
  const surface = await inspect(tab);
  const other = page === "X", object = other ? 3 : page;
  assert.equal(surface.page, object);
  assert.equal(surface.stream, other ? 5 : object + 3);
  assert.equal(surface.text, (other ? "First" : ["Alpha", "Bravo", "Cedar"][page - 3]) + " page");
  assert.equal(surface.paint, paint);
  assert.equal(surface.selectable, paint.includes("S"));
  return surface;
}

async function hit(tab, index, enabled) {
  const before = await tab.evaluate(i => {
    const canvas = document.querySelector("canvas"), rect = canvas.getBoundingClientRect();
    const [a, , b] = race.pdf.glyphs[i].quad;
    race.lookup = null;
    return { frame: race.pdf.frame, clicks: race.clicks, hits: race.hits,
      x: rect.left + (a[0] + b[0]) / 2 * rect.width / canvas.width,
      y: rect.top + (a[1] + b[1]) / 2 * rect.height / canvas.height };
  }, index);
  await tab.mouse.click(before.x, before.y);
  assert.deepEqual(await tab.evaluate(() => [race.clicks, race.hits]), [before.clicks + 1, before.hits + Number(enabled)]);
  if (enabled) {
    await tab.waitForFunction(() => race.lookup);
    assert.deepEqual(await tab.evaluate(() => race.lookup), { frame: before.frame, range: { start: index, end: index + 1 } });
  }
  record(tab, enabled ? "hit" : "no-hit", before.frame, index);
}

async function select(tab, text, start = 0) {
  await tab.fill("#query", text);
  const frame = await tab.evaluate(() => { race.lookup = null; return race.pdf.frame; });
  await tab.press("#query", "Enter");
  await tab.waitForFunction(() => race.lookup);
  assert.deepEqual(await tab.evaluate(() => race.lookup), { frame, range: { start, end: start + text.length } });
  record(tab, "select", frame, start, start + text.length);
}

// A real readwrite transaction excludes later writers. Keep it active with
// IDB requests only until the competing transactions have actually started.
async function lock(tab) {
  await tab.evaluate(async () => {
    const { openSidecars } = await import("/sidecar.js");
    const db = await openSidecars("hebi-local");
    const tx = db.transaction("journals", "readwrite");
    const store = tx.objectStore("journals");
    let locked = true;
    function next() { if (locked) store.count().onsuccess = next; }
    next();
    race.unlock = () => { locked = false; db.close(); };
  });
}

async function queueSave(tab) {
  await tab.workers()[0].evaluate(() => {
    const open = IDBDatabase.prototype.transaction;
    IDBDatabase.prototype.transaction = function (...args) {
      const tx = open.apply(this, args);
      IDBDatabase.prototype.transaction = open;
      if (tx.mode !== "readwrite") throw Error("expected a writer");
      postMessage({ transaction: "queued" });
      tx.addEventListener("complete", () => postMessage({ transaction: "committed" }));
      return tx;
    };
  });
  await tab.evaluate(() => { race.transaction = null; document.querySelector("#mark").click(); });
  await tab.waitForFunction(() => race.transaction);
  assert.equal(await tab.evaluate(() => race.transaction), "queued");
}

async function journal(tab, page, outcomes) {
  const summary = await tab.evaluate(async () => {
    const { entries, progress } = (await race.journals()).find(j => j.entries.length);
    return { page: progress.position.anchor.Pdf.start.page, sequence: progress.sequence,
      notes: new Set(entries.map(e => e.operation.note_id)).size,
      operations: new Set(entries.map(e => e.operation.operation_id)).size,
      entries: entries.map(({ operation, outcome }) => {
        const { start, end } = operation.change.Put.locator.anchor.Pdf;
        return { page: start.page, from: start.glyph, to: end.glyph, quads: start.quads,
          edit: operation.change.Put.user_input === "v2", expected: operation.expected_version,
          outcome: outcome.Saved?.version ?? -outcome.Conflict.actual_version };
      }) };
  });
  record(tab, "journal", summary.page[0], summary.sequence, summary.entries.map(e => e.outcome));
  assert.deepEqual(summary.page, [page, 0]);
  assert.equal(summary.operations, outcomes.length);
  assert.deepEqual(summary.entries.map(e => e.outcome), outcomes);
  for (const [i, entry] of summary.entries.entries()) {
    const page = i ? 5 : 3, stream = page + 3;
    assert.deepEqual(entry.page, [page, 0]);
    assert.deepEqual(entry.from, [[stream, 0], entry.edit ? 1 : 0]);
    assert.deepEqual(entry.to, [[stream, 0], 5]);
    if (entry.edit) assert.deepEqual(entry.quads, summary.entries[1].quads.slice(1));
    else assert.equal(entry.quads.length, 5);
    assert.equal(entry.edit, entry.outcome === 2);
    assert.equal(entry.expected, entry.edit ? 1 : 0);
  }
  assert.equal(summary.notes, Math.min(2, outcomes.length));
  return summary;
}

async function close(tab) {
  const n = await tab.evaluate(() => race.closed.length);
  await tab.click("#close");
  await tab.waitForFunction(n => race.closed.length === n + 1 && race.terminated === n + 1, n);
  assert.equal(await tab.evaluate(() => race.closed.at(-1)), 0);
  assert.equal(await tab.locator("canvas").count(), 0);
}

async function turns(tab) {
  await tab.setInputFiles("#file", book);
  await ready(tab, "1 / 3", 0);
  await hit(tab, 2, true);
  await select(tab, "Alpha");
  await screen(tab, 3, "SSSSS");
  await gate(tab, "reply:highlight", "save");
  await gate(tab, "send:confirm", "B");
  await lock(tab);
  await queueSave(tab);
  await tab.click("#next");
  assert.equal(await tab.evaluate(() => race.renders), 2);
  assert.equal(await tab.evaluate(() => race.transaction), "queued");
  await tab.evaluate(() => race.unlock());
  await held(tab, "save");
  await held(tab, "B");
  assert.equal(await tab.evaluate(() => race.transaction), "committed");
  await release(tab, "save", "drop");
  const b = await screen(tab, 4);
  await hit(tab, 2, false);
  const saved = await journal(tab, 3, [1]);

  await gate(tab, "reply:render", "rotated");
  await tab.click("#rotate");
  await held(tab, "rotated");
  assert.equal(await tab.evaluate(() => race.buffers), 1);
  await gate(tab, "send:confirm", "C");
  await tab.click("#next");
  await held(tab, "C");
  const c = await screen(tab, 5);
  assert.ok(b.width > b.height && c.width < c.height);
  await hit(tab, 2, false);
  assert.equal(await tab.textContent("#position"), "1 / 3");
  assert.deepEqual(await journal(tab, 3, [1]), saved);

  await release(tab, "C", "keep");
  await ready(tab, "3 / 3", 1);
  await hit(tab, 2, true);
  const shown = await screen(tab, 5, "  S");
  const final = await journal(tab, 5, [1]);
  assert.deepEqual(final.entries, saved.entries);
  assert.equal(final.sequence, saved.sequence + 1);
  await release(tab, "B");
  await tab.waitForFunction(() => race.stale.length === 1);
  await release(tab, "C");
  await tab.waitForFunction(() => race.stale.length === 2);
  assert.deepEqual(await tab.evaluate(() => race.stale), [b.frame, c.frame]);
  await release(tab, "rotated");
  await ready(tab, "3 / 3", 1);
  assert.deepEqual(await screen(tab, 5, "  S"), shown);
  assert.deepEqual(await journal(tab, 5, [1]), final);
  await close(tab);
  return saved.entries[0];
}

async function reopen(tab, count) {
  await tab.setInputFiles("#file", book);
  await ready(tab, "3 / 3", count);
  assert.equal(await tab.textContent("#notice"), "已恢复进度");
  await screen(tab, 5, count === 1 ? "" : " MMMM");
}

async function restore(tab, original) {
  await tab.click("#contents");
  await tab.locator("#toc nav button").first().click();
  await ready(tab, "1 / 3", 1);
  assert.equal(await tab.textContent("#notice"), "其他窗口正在记录进度");
  const first = await screen(tab, 3, "MMMMM");
  await tab.click("#more");
  await ready(tab, "1 / 3", 1);
  assert.ok((await screen(tab, 3, "MMMMM")).width > first.width);
  await tab.click("#rotate");
  await ready(tab, "1 / 3", 1);
  const rotated = await screen(tab, 3, "MMMMM");
  assert.ok(rotated.width < rotated.height);
  await hit(tab, 0, true);
  await hit(tab, 4, true);
  await select(tab, "Alpha");
  await tab.click("#mark");
  await tab.waitForFunction(() => document.querySelector("#notice").textContent === "此处已有高亮");
  await screen(tab, 3, "MMMMM");
  assert.deepEqual((await journal(tab, 5, [1])).entries[0], original);
  await tab.click("#contents");
  await tab.locator("#toc nav button").last().click();
  await ready(tab, "3 / 3", 1);
}

// The UI only creates highlights. Use a separate sidecar WASM instance on the
// same journal for a real v1 -> v2 edit racing a stale create from the peer.
async function conflict(owner, peer) {
  await select(peer, "Cedar");
  for (const name of ["v1", "existing"]) {
    await select(owner, "Cedar");
    await gate(owner, "reply:highlight", name);
    await owner.click("#mark");
    await held(owner, name);
  }
  // The retry must include the complete projection even if v1 never arrived.
  // Neither reply may clear the selection made since the retry was sent.
  await select(owner, "page", 6);
  await release(owner, "existing");
  await ready(owner, "3 / 3", 2);
  assert.equal(await owner.textContent("#notice"), "此处已有高亮");
  const retried = await screen(owner, 5, "MMMMM SSSS");
  await release(owner, "v1", "keep");
  assert.deepEqual(await inspect(owner), retried);
  await journal(owner, 5, [1, 1]);
  await select(owner, "edar", 1);
  const request = await owner.evaluate(async () => {
    const [{ scope, entries }] = await race.journals();
    const operation = entries[1].operation;
    operation.operation_id = crypto.randomUUID();
    operation.expected_version = 1;
    operation.change.Put.user_input = "v2";
    // The new range drops the first glyph. Keep the matching native quads.
    const locator = operation.change.Put.locator;
    locator.context = null;
    locator.anchor.Pdf.start.glyph[1] = race.lookup.range.start;
    locator.anchor.Pdf.start.quads = locator.anchor.Pdf.start.quads.slice(race.lookup.range.start);
    return { scope, operation, read_only: false };
  });
  const wasm = readFileSync(new URL("../../target/wasm32-unknown-unknown/release/examples/sidecar.wasm", import.meta.url));
  await lock(peer);
  const worker = owner.workers()[0];
  await worker.evaluate(async ({ request, bytes }) => {
    const { transact, openSidecars, exchange } = await import("/sidecar.js");
    const db = await openSidecars("hebi-local");
    const { instance } = await WebAssembly.instantiate(Uint8Array.fromBase64(bytes));
    self.edit = transact(db, request.scope, () => true,
      image => exchange(instance.exports, request, image)).finally(() => db.close());
  }, { request, bytes: wasm.toString("base64") });
  record(owner, "edit.queued", request.operation.expected_version);
  await queueSave(peer);
  await peer.evaluate(() => race.unlock());
  assert.deepEqual(await worker.evaluate(async () => (await self.edit).Ok.outcome), { Saved: { version: 2 } });
  await peer.waitForSelector("body[data-state=conflict]");
  assert.equal(await peer.evaluate(() => race.transaction), "committed");
  const history = await journal(owner, 5, [1, 1, 2, -2]);
  await select(owner, "page", 6);
  await release(owner, "v1");
  await screen(owner, 5, "MMMMM SSSS");
  assert.deepEqual(await journal(owner, 5, [1, 1, 2, -2]), history);
}

async function replace(owner, peer) {
  await gate(peer, "reply:render", "old");
  await peer.click("#prev");
  await held(peer, "old");
  await close(peer);
  assert.equal(await peer.evaluate(() => race.buffers), 1);
  await screen(owner, 5, "MMMMM SSSS");
  await peer.setInputFiles("#file", replacement);
  await ready(peer, "1 / 2", 0);
  const other = await screen(peer, "X");
  await release(peer, "old");
  assert.deepEqual(await screen(peer, "X"), other);
  await hit(peer, 2, true);
  await hit(owner, 2, true);
  await screen(owner, 5, "MMSMM");
  const retired = await peer.evaluate(() => race.terminated);
  await reopen(peer, 2);
  await peer.waitForFunction(n => race.terminated === n + 1, retired);
  assert.deepEqual(await peer.evaluate(async () => (await race.journals()).map(j => j.entries.length).sort()), [0, 4]);
  await journal(peer, 5, [1, 1, 2, -2]);
  await close(peer);
  await close(owner);
}

// Two distinct saves on the same confirmed frame. A frame check alone cannot
// distinguish the older projection from the newer projection of both notes.
async function lateReceipt(tab) {
  await tab.setInputFiles("#file", replacement);
  await ready(tab, "1 / 2", 0);
  for (const [name, text, start] of [["first", "First", 0], ["second", "page", 6]]) {
    await select(tab, text, start);
    await gate(tab, "reply:highlight", name);
    await tab.click("#mark");
    await held(tab, name);
  }
  await release(tab, "second");
  await ready(tab, "1 / 2", 2);
  const before = await screen(tab, "X", "MMMMM MMMM");
  await release(tab, "first");
  const after = await inspect(tab);
  await close(tab);
  await tab.setInputFiles("#file", replacement);
  await ready(tab, "1 / 2", 2);
  const reopened = await screen(tab, "X", "MMMMM MMMM");
  record(tab, "visible", before.count, after.count, reopened.count);
  await close(tab);
  assert.deepEqual([after.count, after.paint], [before.count, before.paint], "late save replaced a newer projection");
}

const browser = await chromium.launch({ channel: process.env.HEBI_BROWSER });
const service = await serve();
const report = { host: "web", case: "races", browser: browser.version(), events, workers: [] };
try {
  const context = await browser.newContext({ viewport: { width: 1120, height: 780 } });
  context.setDefaultTimeout(10000);
  const errors = [];
  context.on("weberror", e => errors.push(e.error().message));
  await context.exposeBinding("traceRace", ({ page }, ...args) => record(page, ...args));
  await context.addInitScript(observe);
  peer = await context.newPage();
  await peer.goto(service.url);
  const original = await turns(peer);
  await reopen(peer, 1);
  const owner = await context.newPage();
  await owner.goto(service.url);
  await reopen(owner, 1);
  await restore(peer, original);
  await conflict(owner, peer);
  await replace(owner, peer);
  await lateReceipt(peer);
  for (const tab of [peer, owner]) {
    const { closed, terminated, buffers, held, gates } = await tab.evaluate(() => ({
      closed: race.closed, terminated: race.terminated, buffers: race.buffers,
      held: Object.keys(race.held), gates: Object.keys(race.gates),
    }));
    assert.deepEqual(closed, Array(terminated).fill(0));
    assert.deepEqual([buffers, held, gates], [0, [], []]);
    report.workers.push({ reserved: closed, terminated, buffers });
  }
  assert.deepEqual(errors, []);
  console.log(JSON.stringify({ ...report, status: "pass" }));
} catch (error) {
  console.error(JSON.stringify({ ...report, status: "fail" }));
  throw error;
} finally {
  await browser.close();
  service.server.close();
}
