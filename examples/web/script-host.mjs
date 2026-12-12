// Offline capability check, independent of the M0 reader and any publication.
import assert from "node:assert/strict";
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";

const readerJs = readFileSync(new URL("script-host.js", import.meta.url));
const documentJs = readFileSync(new URL("script-document.js", import.meta.url));
const origin = {};
const servers = [];
const requests = [], failures = [], received = [], errors = [];
const pending = new Set();
const html = '<!doctype html><meta charset="utf-8">';
const topLevel = html + '<link rel="icon" href="data:,"><body>';
const pixel = '<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>';

function serve(role, path, res) {
  received.push(role + path);
  res.setHeader("Cache-Control", "no-store");
  function send(type, body) {
    res.writeHead(200, { "Content-Type": type }).end(body);
  }
  if (role === "reader") {
    if (path === "/host.js") return send("text/javascript", readerJs);
    if (path === "/") {
      res.setHeader("Content-Security-Policy", `default-src 'none'; script-src 'self'; ` +
        `img-src data:; frame-src ${origin.A} ${origin.B}`);
      return send("text/html", topLevel + '<main>Static alternative</main><script src="/host.js"></script>');
    }
  } else if (role === "witness") {
    return path.endsWith(".svg") ? send("image/svg+xml", pixel) : send("text/html", topLevel + "Control");
  } else {
    if (path === "/document.js") return send("text/javascript", documentJs);
    if (path === "/pixel.svg") return send("image/svg+xml", pixel);
    if (path === "/pending.svg") {
      pending.add(role);
      res.on("close", () => pending.delete(role));
      return;
    }
    if (path === "/redirect.svg" || path === "/redirect") {
      return res.writeHead(302, { Location: origin.witness + path }).end();
    }
    if (["/first", "/second", "/other", "/box", "/reopen", "/direct", "/via"].includes(path)) {
      res.setHeader("Content-Security-Policy", "default-src 'none'; script-src 'self'; " +
        "img-src 'self'; frame-src 'self'; connect-src 'none'; worker-src 'none'; form-action 'none'");
      const next = path === "/via" ? "/redirect" : origin.witness + "/direct";
      return send("text/html", html + `<article>Chapter</article><button>Box</button><a href="${next}">Next</a>
        <script src="/document.js" data-reader="${origin.reader}" data-witness="${origin.witness}"></script>`);
    }
  }
  res.writeHead(404).end();
}

async function openDocument(page, name, book, grant) {
  await page.evaluate(args => mount(...args), [name, origin[book], grant]);
  await page.waitForFunction(name => views.get(name).ticks >= 3, name);
  return page.frame({ name });
}

async function stop(page, grant, frames) {
  await page.evaluate(grant => dispose(grant), grant);
  const count = () => page.evaluate(id => traffic.get(`tick:${id}`), grant);
  const before = await count();
  assert.ok(before > 0);
  await delay(300);
  const after = await count();
  console.log({ disposed: grant, before, after, pending: [...pending] });
  assert.equal(after, before, "heartbeat after disposal");
  assert.ok(frames.every(frame => frame.isDetached()));
  assert.ok(!pending.has(grant), "image request still pending");
  assert.ok(failures.some(([url, reason]) => url === origin[grant] + "/pending.svg" &&
    reason === "net::ERR_ABORTED"));
}

async function check(context) {
  const page = await context.newPage();
  await page.goto(origin.witness + "/control");
  await page.goto(origin.reader);
  await page.evaluate(url => mount("first", url), origin.A);
  assert.ok(await page.locator("main").isVisible());
  assert.equal(page.frames().length, 1);
  assert.ok(!received.some(path => /^[AB]\//.test(path)));

  const first = await openDocument(page, "first", "A", "A");
  const second = await openDocument(page, "second", "A", "A");
  const other = await openDocument(page, "other", "B", "B");
  await first.getByRole("button").click();
  await first.waitForFunction(() => report.box && report.resources && report.blocked.length >= 3);
  const [a, a2, b] = await Promise.all([first, second, other].map(f => f.evaluate(() => report)));
  console.dir({ first: a, second: a2, other: b }, { depth: null });
  assert.deepEqual([a.origin, a2.origin, b.origin], [origin.A, origin.A, origin.B]);
  assert.ok(a.parentSeparate && a2.parentSeparate && b.parentSeparate && b.firstSeparate);
  assert.equal(a2.shared, "Chapter one");
  assert.deepEqual(a.box, { origin: "null", parentSeparate: true, readerSeparate: true,
    siblingSeparate: true, noFrameElement: true, overflow: true });
  assert.deepEqual(a.size, [180, 90]);
  assert.deepEqual(a.after, a.size);
  assert.equal(await page.locator("main").textContent(), "Static alternative");
  assert.equal(await first.locator("article").textContent(), "Chapter one");
  assert.equal(await second.locator("article").textContent(), "Chapter");
  assert.ok(await page.evaluate(() => !accepts(views.get("second"), views.get("first").last)));
  assert.deepEqual(a.before, [null, null]);
  assert.deepEqual(a2.before, ["/first", "/first"]);
  assert.deepEqual(b.before, [null, null]);
  assert.deepEqual(await page.evaluate(() => [localStorage.book, sessionStorage.book]),
    [undefined, undefined]);
  assert.deepEqual(a.resources, [true, false, false, false]);
  assert.deepEqual(a.blocked.map(([rule]) => rule).sort(), ["connect-src", "img-src", "img-src"]);
  assert.ok(received.includes("A/pixel.svg") && received.includes("A/redirect.svg"));
  assert.deepEqual(failures.filter(([url]) => url.startsWith(origin.witness + "/")).sort(), [
    [origin.witness + "/element.svg", "csp"], [origin.witness + "/redirect.svg", "csp"],
  ]);

  assert.deepEqual(pending, new Set(["A", "B"]));
  const ticks = await page.evaluate(() => views.get("other").ticks);
  await stop(page, "A", [first, second, ...first.childFrames()]);
  assert.ok(pending.has("B"));
  assert.ok(await page.evaluate(() => views.get("other").ticks) > ticks);
  await stop(page, "B", [other]);
  assert.ok(await page.locator("main").isVisible());
  assert.equal(await page.evaluate(() => views.size), 0);
  const reopen = await openDocument(page, "reopen", "A", "new");
  const sameTab = await reopen.evaluate(() => report.before);
  await page.close();

  const next = await context.newPage();
  await next.goto(origin.reader);
  const again = await openDocument(next, "reopen", "B", "next");
  const newTab = await again.evaluate(() => report.before);
  console.log({ sameTab, newTab });
  assert.deepEqual(sameTab, ["/first", "/first"]);
  assert.deepEqual(newTab, ["/other", null]);

  for (const name of ["direct", "via"]) {
    const frame = await openDocument(next, name, "A", name);
    const count = await next.evaluate(() => blocked.length);
    await frame.getByRole("link").click();
    await next.waitForFunction(n => blocked.length > n, count);
  }
  const navigation = await next.evaluate(() => blocked);
  console.log({ navigation });
  assert.deepEqual(navigation.map(([rule]) => rule), ["frame-src", "frame-src"]);
  assert.ok(received.includes("A/redirect"));
  assert.deepEqual(received.filter(path => path.startsWith("witness/")), ["witness/control"]);
  assert.deepEqual(errors, []);
}

let browser;
try {
  for (const role of ["reader", "A", "B", "witness"]) {
    const server = createServer((req, res) => serve(role, req.url, res));
    servers.push(server);
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    origin[role] = `http://127.0.0.1:${server.address().port}`;
  }
  const channel = process.env.HEBI_BROWSER;
  browser = await chromium.launch({ channel, headless: true });
  console.log({ browser: channel ?? "chromium", version: browser.version(), origin });
  const context = await browser.newContext();
  context.setDefaultTimeout(10000);
  context.on("page", p => p.on("pageerror", error => errors.push(error.message)));
  context.on("request", r => requests.push([r.resourceType(), r.url()]));
  context.on("requestfailed", r => failures.push([r.url(), r.failure().errorText]));
  await check(context);
  console.log("STATIC ONLY: closing a frame does not clear origin storage.");
} finally {
  console.log({ requests, failures, received });
  await browser?.close();
  for (const server of servers) {
    server.close();
    server.closeAllConnections();
  }
}
