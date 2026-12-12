// One contract against real processes and real browser transactions.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";

const identity = { document_id: "book", revision: { Stable: "storage:v1" } };
const scope = { user_id: "reader", identity };
const point = { occurrence: 0, resource: "chapter.xhtml", node_path: [0, 1], offset: 2,
  unit: "Utf16CodeUnit", bias: "After" };
const locator = { identity,
  anchor: { Epub: { cfi: "epubcfi(/6/2!/4/1:2[forbidden,tail])", start: point, end: null } },
  context: { prefix: "", quote: "forbidden quote", suffix: "" } };
const put = (operation_id, expected_version, user_input) => ({
  operation_id, expected_version, note_id: "note", change: { Put: { user_input, locator } },
});

async function contract(name, { send, restart, images }) {
  const commit = operation => send({ scope, operation, read_only: false });
  const receipt = id => send({ scope, receipt: id, read_only: true });
  const history = async (key = scope) => (await send({ scope: key, read_only: true })).Ok;
  const create = put("create", 0, "first");
  assert.deepEqual(await send({ scope, operation: create, read_only: true }), { Err: "Access(Denied)" });
  assert.deepEqual(await images(), []);
  const first = await commit(create);
  assert.deepEqual(first.Ok, { scope, operation_id: "create", expected_version: 0, note_id: "note",
    outcome: { Saved: { version: 1 } } });
  assert.deepEqual(await commit(create), first);
  assert.deepEqual(await commit(put("create", 0, "replacement")), { Err: "ReusedOperationId" });
  const edits = [put("left", 1, "left"), put("right", 1, "right")];
  const receipts = await Promise.all(edits.map(commit));
  const outcomes = receipts.map(r => r.Ok.outcome);
  assert.deepEqual(outcomes.find(o => o.Saved), { Saved: { version: 2 } });
  assert.deepEqual(outcomes.find(o => o.Conflict), { Conflict: { actual_version: 2 } });
  const merge = put("merge", 2, "合并 📚");
  await commit(merge); // Discard the durable receipt, then close the page/process.
  await restart();
  const reconciled = await receipt("merge");
  assert.deepEqual(reconciled.Ok.outcome, { Saved: { version: 3 } });
  assert.deepEqual(await receipt("missing"), { Ok: null });
  const recovered = await history();
  assert.equal(recovered.length, 4);
  assert.deepEqual(recovered.map(e => e.outcome), [first.Ok.outcome, { Saved: { version: 2 } },
    { Conflict: { actual_version: 2 } }, { Saved: { version: 3 } }]);
  assert.deepEqual(recovered.slice(1, 3).map(e => e.operation.change.Put.user_input).sort(), ["left", "right"]);
  assert.equal(recovered[3].operation.change.Put.user_input, "合并 📚");
  assert.deepEqual(await commit(merge), reconciled);
  for (const [index, edit] of edits.entries()) {
    assert.deepEqual(await receipt(edit.operation_id), receipts[index]);
    assert.deepEqual(await commit(edit), receipts[index]);
  }
  assert.deepEqual(await commit(create), first);
  assert.deepEqual(await history(), recovered);
  assert.deepEqual(await history({ ...scope, user_id: "other" }), []);
  assert.deepEqual(await history({ ...scope, identity: { ...identity, revision: { Temporary: "storage:v1" } } }), []);
  const raw = await images();
  assert.equal(raw.length, 1);
  assert.ok(raw[0].startsWith("HSC1") && raw[0].includes("合并 📚"));
  assert.ok(!raw[0].includes("forbidden"), "a protected quote or assertion reached storage");
  console.log(name, { recovered: recovered.length, head: reconciled.Ok.outcome.Saved.version,
    conflicts: recovered.filter(e => e.outcome.Conflict).length, images: raw.length });
}

const assets = new Map([
  ["/", ["text/html", '<!doctype html><link rel="icon" href="data:,">']],
  ["/sidecar.js", ["text/javascript", readFileSync("examples/web/sidecar.js")]],
  ["/sidecar.wasm", ["application/wasm", readFileSync("target/wasm32-unknown-unknown/release/examples/sidecar.wasm")]],
]);
const server = createServer((req, res) => {
  const asset = assets.get(req.url);
  if (!asset) return res.writeHead(404).end();
  res.writeHead(200, { "Content-Type": asset[0] }).end(asset[1]);
});
const directory = mkdtempSync(join(tmpdir(), "hebi-sidecar-"));
let browser;
try {
  await contract("FileStore", {
    send: command => new Promise((resolve, reject) => {
      const binary = process.platform === "win32" ? "sidecar.exe" : "sidecar";
      const child = execFile(join("target/release/examples", binary), [directory], { timeout: 10000 },
        (error, stdout) => error ? reject(error) : resolve(stdout));
      child.stdin.end(JSON.stringify(command));
    }).then(JSON.parse),
    restart() {}, // Each request already uses a fresh native process.
    images: () => readdirSync(directory).filter(f => f.endsWith(".hebi"))
      .map(file => readFileSync(join(directory, file), "utf8")),
  });

  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  browser = await chromium.launch({ channel: process.env.HEBI_BROWSER, headless: true });
  console.log({ browser: browser.version() });
  const context = await browser.newContext();
  const errors = [];
  context.on("page", p => p.on("pageerror", error => errors.push(error.message)));
  let page;
  async function restart() {
    await page?.close();
    page = await context.newPage();
    await page.goto(`http://127.0.0.1:${server.address().port}`);
    await page.evaluate(async () => {
      const { openSidecars, transact, applyProbe } = await import("/sidecar.js");
      const { instance } = await WebAssembly.instantiateStreaming(fetch("/sidecar.wasm"));
      const db = await openSidecars("hebi-contract");
      window.command = (cmd, deny) => transact(db, cmd.scope, phase => phase !== deny,
        previous => applyProbe(instance.exports, cmd, previous));
      window.images = () => new Promise((resolve, reject) => {
        const request = db.transaction("journals").objectStore("journals").getAll();
        request.onerror = () => reject(request.error);
        request.onsuccess = () => resolve(request.result.map(bytes => new TextDecoder().decode(bytes)));
      });
    });
  }
  await restart();
  const send = cmd => page.evaluate(cmd => window.command(cmd), cmd);
  const images = () => page.evaluate(() => window.images());
  await contract("IndexedDB", { send, images, restart });
  const before = await images();
  const last = { scope, operation: put("expired", 3, "never publish"), read_only: false };
  await assert.rejects(page.evaluate(cmd => window.command(cmd, "publish"), last), /access expired/);
  await restart();
  assert.deepEqual(await images(), before);
  console.log("IndexedDB: revocation after put aborted; previous image recovered");
  const lost = { scope, operation: put("lost", 3, "published"), read_only: false };
  await assert.rejects(page.evaluate(cmd => window.command(cmd, "deliver"), lost), /access expired/);
  await restart();
  const receipt = await send({ scope, receipt: "lost", read_only: true });
  assert.deepEqual(receipt.Ok.outcome, { Saved: { version: 4 } });
  assert.deepEqual(await send(lost), receipt);
  assert.deepEqual(errors, []);
  console.log("IndexedDB: delivery denied after commit; receipt recovered on next page");
} finally {
  await browser?.close();
  server.close();
  server.closeAllConnections();
  rmSync(directory, { recursive: true, force: true });
}
