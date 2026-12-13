// Test host for the CC0 atlas, never loaded by the Web reader.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { createServer } from "node:http";
import { createInterface } from "node:readline";

const app = "https://reader.atlas.invalid/";
const verified = new WeakSet();
const newOrigin = () => `https://${randomUUID()}.atlas.invalid`;
const shell = `<!doctype html><meta charset="utf-8"><style>
  body { margin:30px auto; width:640px; background:#e8eeed; color:#17283f; font:16px sans-serif }
  header { display:flex; align-items:center; justify-content:space-between; margin-bottom:18px }
  strong { font: bold 22px serif } small { text-transform:uppercase; letter-spacing:2px; color:#28695b }
  iframe { display:block; border:0; width:640px; height:360px }
  main { background:#fcf7e8; box-shadow:0 8px 24px #17283f18; border-radius:10px; overflow:hidden }
  section, nav { padding:40px; height:280px; line-height:1.6 }
  h1 { font:36px serif } button { padding:12px 18px; border:none; border-radius:24px; color:white; background:#28695b }
</style><header><strong>Hebi &nbsp; / &nbsp; A pocket moon atlas</strong><small></small></header>
<main><section hidden><h1>No static alternative</h1><p></p><button>Back to contents</button></section>
<nav hidden><h1>Contents</h1><ol></ol></nav></main>`;

// The only message is a bounded heartbeat. No navigation, persistence or native API.
function installShell() {
  let view, last;
  const missing = document.querySelector("section"), toc = document.querySelector("nav");
  document.querySelector("button").onclick = () => {
    missing.hidden = true;
    toc.hidden = false;
  };
  function accepts(event) {
    if (!view || event.data !== "phase:tick") return false;
    const win = view.frame.contentWindow;
    if (view.mode === "container") return event.origin === "null" && event.source === win.frames[0];
    return view.mode === "fxl" && event.origin === view.origin && event.source === win;
  }
  window.ticks = 0;
  addEventListener("message", event => {
    if (event.data === "phase:tick") console.debug("atlas:tick");
    if (!accepts(event)) return;
    last = event;
    window.ticks++;
  });
  window.receipt = () => accepts.bind(null, last);
  window.leave = () => {
    const frame = view?.frame;
    view = null;
    last = null;
    frame?.remove();
    window.ticks = 0;
  };
  window.show = ({ mode, src, label, titles, occurrence }) => {
    document.querySelector("small").textContent = label;
    missing.hidden = mode !== "missing";
    toc.hidden = true;
    if (!missing.hidden) {
      missing.querySelector("p").textContent = `${titles[occurrence]} requires a scripted chapter.`;
      toc.querySelector("ol").replaceChildren(...titles.map(title => {
        const li = document.createElement("li");
        li.textContent = title;
        return li;
      }));
      return;
    }
    const frame = document.createElement("iframe");
    frame.sandbox = mode === "static" ? "" : "allow-scripts allow-same-origin";
    frame.src = src;
    view = { frame, mode, origin: new URL(src).origin };
    document.querySelector("main").append(frame);
  };
}

function installSystem({ origin, version }) {
  if (location.origin !== origin || !location.pathname.startsWith("/live/")) return;
  const spine = location.pathname.endsWith("/plate.xhtml");
  const scripted = spine || location.pathname.endsWith("/dial.xhtml");
  const system = Object.freeze({
    name: "Hebi", version, layoutStyle: spine ? "paginated" : "scrolling",
    hasFeature(feature, requested = "1.0") {
      if (requested !== "1.0") return false;
      if (feature === "spine-scripting") return spine;
      return scripted && (feature === "dom-manipulation" || feature === "mouse-events");
    },
  });
  Object.defineProperty(navigator, "epubReadingSystem", { value: system });
}

// Only the current mount's exact document and script requests can receive bytes.
async function surface(browser, origin) {
  const context = await browser.newContext({ offline: true, serviceWorkers: "block",
    acceptDownloads: false, viewport: { width: 740, height: 460 } });
  context.setDefaultTimeout(10000);
  const files = new Map(), requests = [], failures = [], errors = [];
  context.on("request", r => requests.push([r.resourceType(), r.url()]));
  context.on("requestfailed", r => failures.push([r.url(), r.failure().errorText]));
  const page = await context.newPage();
  page.on("pageerror", error => errors.push(error.message));
  const policy = "default-src 'none'; base-uri 'none'; form-action 'none'; style-src 'unsafe-inline'; ";
  await context.route("**/*", route => {
    const req = route.request();
    const file = files.get(req.url());
    if (!file || req.method() !== "GET" || req.resourceType() !== file.type ||
        (file.owner && req.frame().url() !== file.owner)) return route.abort("blockedbyclient");
    return route.fulfill({ body: file.body, contentType: `${file.mime}; charset=utf-8`, headers: {
      "Cache-Control": "no-store", "X-Content-Type-Options": "nosniff",
      "Content-Security-Policy": policy + file.csp,
    } });
  });
  files.set(app, { type: "document", body: shell, mime: "text/html", csp: `frame-src ${origin}` });
  await page.goto(app);
  files.clear();
  await page.evaluate(installShell);
  return { context, page, files, requests, failures, errors };
}

export const storage = frame => frame.evaluate(() => [localStorage.getItem("phase"), sessionStorage.getItem("day")]);

// Exercise the same context, sandbox, origin partition and router before delivery.
async function controlFrame(surface, origin, name) {
  const src = `${origin}/${name}`;
  surface.files.set(src, { type: "document", body: "<!doctype html><body>Control", mime: "text/html",
    csp: `frame-src ${origin}/box` });
  await surface.page.evaluate(src => { leave(); show({ mode: "fxl", src }); }, src);
  await surface.page.frameLocator("iframe").getByText("Control").waitFor();
  return surface.page.frame({ url: src });
}

export async function checkReopen(browser, origin) {
  const fresh = await surface(browser, origin);
  try {
    const reopened = await storage(await controlFrame(fresh, origin, "reopen"));
    console.log({ origin, reopened });
    assert.deepEqual(reopened, [null, null]);
  } finally {
    await fresh.context.close();
  }
}

export async function verify(browser) {
  verified.delete(browser);
  const received = [];
  const server = createServer((req, res) => {
    received.push(req.url);
    res.writeHead(200, { "Content-Type": "text/plain" }).end("control");
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const witness = `http://127.0.0.1:${server.address().port}`;
  const origin = newOrigin();
  try {
    const control = await browser.newPage();
    await control.goto(witness + "/control");
    await control.close();
    const sample = await surface(browser, origin);
    try {
      const first = await controlFrame(sample, origin, "first");
      assert.equal(await first.evaluate(() => self.origin), origin);
      sample.files.set(origin + "/box", { type: "document", body: "<!doctype html><body>Dial",
        mime: "text/html", csp: "" });
      await first.evaluate(() => {
        const box = document.createElement("iframe");
        box.sandbox = "allow-scripts";
        box.src = "/box";
        document.body.append(box);
      });
      await first.frameLocator("iframe").getByText("Dial").waitFor();
      const inner = await first.childFrames()[0].evaluate(() => [self.origin, frameElement === null]);
      assert.deepEqual(inner, ["null", true]);
      await first.evaluate(() => { localStorage.phase = "control"; sessionStorage.day = "1"; });
      const shared = await storage(await controlFrame(sample, origin, "second"));
      assert.deepEqual(shared, ["control", "1"]);
      assert.deepEqual(await storage(sample.page), [null, null]);
      await assert.rejects(sample.page.goto(witness + "/offline"), /ERR_BLOCKED_BY_CLIENT/);
      assert.deepEqual(sample.failures, [[witness + "/offline", "net::ERR_BLOCKED_BY_CLIENT"]]);
      assert.deepEqual(received, ["/control"]);
      console.log({ shared, inner, requests: sample.requests, failures: sample.failures, received });
    } finally {
      await sample.context.close();
    }
    await checkReopen(browser, origin);
    verified.add(browser);
  } finally {
    server.close();
    server.closeAllConnections();
  }
}

export async function openAtlas(browser, path, { optIn = false, granted = true, limitMs = 15000 } = {}) {
  const proof = verified.has(browser);
  const origin = newOrigin();
  const proc = spawn("target/debug/examples/script_epub", [path], { stdio: ["pipe", "pipe", "inherit"] });
  const exited = once(proc, "close");
  const lines = createInterface({ input: proc.stdout })[Symbol.asyncIterator]();
  async function command(line) {
    proc.stdin.write(`${line}\n`);
    const reply = await lines.next();
    assert.ok(!reply.done, "no reply from script_epub");
    return JSON.parse(reply.value);
  }
  const { sha256, toc, version } = await command(JSON.stringify({ opt_in: optIn, granted,
    unique_origin: proof, network_blocked: proof, ephemeral_storage: proof }));
  const host = await surface(browser, origin).catch(error => {
    proc.stdin.end();
    throw error;
  });
  const { page, context, files } = host;
  context.once("close", () => {
    if (!proc.stdin.writableEnded) proc.stdin.end();
  });
  if (proof && optIn && granted) await page.addInitScript(installSystem, { origin, version });
  let mount = 0, timer, stopping;
  function stop(reason = "close") {
    if (stopping) return stopping;
    clearTimeout(timer);
    files.clear();
    proc.stdin.end(reason === "revoke" ? "revoke\n" : "close\n");
    stopping = Promise.all([context.close(), exited]).then(([, [code]]) => {
      assert.equal(code, 0);
      assert.ok(page.isClosed() && !browser.contexts().includes(context));
      assert.deepEqual(host.errors, []);
      assert.deepEqual(host.failures, []);
      console.log({ reason, requests: host.requests, references: files.size });
      return reason;
    });
    return stopping;
  }
  async function show(occurrence) {
    assert.ok(!stopping);
    clearTimeout(timer);
    files.clear();
    await page.evaluate(() => leave());
    const { mode, members, reason, active, script } = await command(occurrence);
    assert.ok(!stopping);
    const live = mode === "fxl" || mode === "container";
    const base = `${origin}/${live ? "live" : "static"}/${++mount}/`;
    if (live) {
      assert.ok(proof && optIn && granted);
      timer = setTimeout(() => stop("limit"), limitMs);
    }
    const target = live ? base + active : null;
    for (const member of members) {
      const url = base + member.path;
      if (member.mime === "text/javascript") {
        assert.ok(target);
        files.set(url, { ...member, type: "script", owner: target, csp: "" });
      } else {
        const csp = url === target ? `script-src ${base + script}` :
          mode === "container" ? `frame-src ${target}` : "";
        files.set(url, { ...member, type: "document", csp });
      }
    }
    const src = members.length ? base + members[0].path : null;
    console.log({ occurrence, mode, reason, src });
    await page.evaluate(data => show(data), { mode, src, titles: toc, occurrence, label: `${mode} / 0${occurrence + 1}` });
    if (src) await page.frameLocator("iframe").locator("body").waitFor();
    if (live) await page.waitForFunction(() => ticks >= 2);
    return { mode, reason, spine: src && page.frame({ url: src }), active: target && page.frame({ url: target }) };
  }
  return { ...host, sha256, origin, show, stop };
}
