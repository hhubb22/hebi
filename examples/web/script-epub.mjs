// Offline acceptance driver. Only the explicit switch requests publication code.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";
import { checkReopen, openAtlas, storage, verify } from "./script-context.mjs";

const [path, choice, ...rest] = process.argv.slice(2);
assert.ok(path && !rest.length && (!choice || choice === "--enable-sample"),
  "usage: node examples/web/script-epub.mjs atlas.epub [--enable-sample]");
const screenshots = process.env.HEBI_SCREENSHOTS;
const mapSource = readFileSync(new URL("cfi-map.js", import.meta.url), "utf8");

async function capture(page, name) {
  if (screenshots) await page.screenshot({ path: join(screenshots, `script-${name}.png`) });
}

async function missing(host, expected) {
  const { page } = host;
  const { mode, reason } = await host.show(2);
  assert.deepEqual([mode, reason], ["missing", expected]);
  assert.equal(page.frames().length, 1);
  assert.ok(await page.getByText("No static alternative").isVisible());
  if (expected === "DisabledByUser") await capture(page, "missing");
  await page.getByRole("button", { name: "Back to contents" }).click();
  assert.ok(await page.getByRole("navigation").isVisible());
  assert.deepEqual(await page.locator("li").allTextContents(),
    ["The lunar cycle", "Field notes", "Observation log"]);
}

async function fallback(browser, expected, options) {
  const host = await openAtlas(browser, path, options);
  try {
    const { mode, reason, spine } = await host.show(0);
    assert.deepEqual([mode, reason], ["static", expected]);
    assert.match(spine.url(), /\/OPS\/print.xhtml$/);
    assert.ok(await spine.getByText("PLATE 01 / PRINT EDITION").isVisible());
    assert.equal(await spine.evaluate(() => navigator.epubReadingSystem), undefined);
    assert.equal(await spine.locator("script").count(), 0);
    if (expected === "DisabledByUser") {
      console.log({ sha256: host.sha256 });
      await capture(host.page, "static");
    }
    const field = await host.show(1);
    assert.equal(field.reason, expected);
    assert.ok(await field.spine.getByText("The dial shows a full moon on day 15.").isVisible());
    assert.equal(await field.spine.locator("script, iframe").count(), 0);
    await missing(host, expected);
    assert.deepEqual(host.requests.map(([type]) => type), ["document", "document", "document"]);
  } finally {
    await host.stop();
  }
}

async function advance(host, frame, spine) {
  const phase = frame.locator("#phase");
  assert.equal(await phase.innerText(), "New moon");
  assert.ok(await phase.isVisible());
  // Test-only provenance for the original label, from the actual XML member.
  // Do not infer a new source anchor from the replacement's DOM path.
  const Mapper = await frame.evaluateHandle(`(() => { ${mapSource}\nreturn CfiMap; })()`);
  const read = await frame.evaluateHandle(({ Mapper, path, body }) => {
    const xml = new DOMParser().parseFromString(body, "application/xhtml+xml");
    const original = xml.getElementById("phase").firstChild;
    const indices = [];
    for (let n = original; n !== xml.documentElement; n = n.parentNode) {
      indices.unshift(Array.prototype.indexOf.call(n.parentNode.childNodes, n));
    }
    const map = new Mapper(document.documentElement, { resource: path,
      texts: [{ path: indices, text: original.data }] });
    return () => {
      const text = document.getElementById("phase").firstChild;
      const range = document.createRange();
      range.setStart(text, 0);
      range.setEnd(text, text.length);
      const value = map.read(range);
      return [value.kind, "start" in value, range.toString()];
    };
  }, { Mapper, ...host.files.get(frame.url()) });
  await Mapper.dispose();
  assert.deepEqual(await read.evaluate(fn => fn()), ["source", true, "New moon"]);
  const before = await phase.screenshot();
  await frame.getByRole("button", { name: "Advance 14 days" }).click();
  assert.equal(await phase.innerText(), "Full moon");
  assert.ok(await phase.isVisible());
  assert.ok(!before.equals(await phase.screenshot()));
  const selection = await read.evaluate(fn => fn());
  await read.dispose();
  assert.deepEqual(selection, ["session", false, "Full moon"]);
  const api = await frame.evaluate(() => {
    const rs = navigator.epubReadingSystem;
    const { atReady, mouse, stable } = document.body.dataset;
    return { atReady, mouse, stable, name: rs.name, version: rs.version, layout: rs.layoutStyle,
      features: [rs.hasFeature("dom-manipulation"), rs.hasFeature("mouse-events", "1.0"),
        rs.hasFeature("spine-scripting"), rs.hasFeature("dom-manipulation", "2.0"),
        rs.hasFeature("touch-events"), rs.hasFeature("unknown")] };
  });
  assert.deepEqual(api, { atReady: "true", mouse: "true", stable: "true", name: "Hebi", version: "0.1.0",
    layout: spine ? "paginated" : "scrolling", features: [true, true, spine, false, false, false] });
  console.log({ active: frame.url(), api, selection });
  await capture(host.page, spine ? "fxl" : "container");
}

async function checkContainer(host) {
  const { mode, spine, active } = await host.show(1);
  assert.equal(mode, "container");
  assert.deepEqual(spine.childFrames(), [active]);
  assert.equal(await spine.evaluate(() => self.origin), host.origin);
  assert.equal(await spine.locator("script").count(), 0);
  assert.deepEqual(await active.evaluate(() => [self.origin, frameElement === null]), ["null", true]);
  const outer = () => spine.evaluate(() => {
    const box = document.querySelector("iframe");
    return { markup: document.body.innerHTML, size: [box.clientWidth, box.clientHeight] };
  });
  const before = await outer();
  assert.deepEqual(before.size, [336, 110]);
  await advance(host, active, false);
  assert.ok(await active.evaluate(() => document.body.offsetHeight > innerHeight));
  assert.deepEqual(await outer(), before);
  const shared = await storage(spine);
  assert.deepEqual(shared, ["full", "15"]);
  console.log({ shared, container: before.size, after: (await outer()).size });
}

async function exercise(browser) {
  const a = await openAtlas(browser, path, { optIn: true });
  const b = await openAtlas(browser, path, { optIn: true });
  let ticks = 0;
  a.page.on("console", msg => { if (msg.text() === "atlas:tick") ticks++; });
  try {
    const first = await a.show(0);
    assert.equal(first.mode, "fxl");
    assert.equal(first.active, first.spine);
    assert.deepEqual(await first.active.evaluate(() => [self.origin, innerWidth, innerHeight]),
      [a.origin, 640, 360]);
    assert.deepEqual(await storage(first.active), [null, null]);
    await advance(a, first.active, true);
    assert.deepEqual(await storage(first.active), ["full", "15"]);
    assert.deepEqual(await storage(a.page), [null, null]);
    const second = await b.show(0);
    assert.notEqual(a.origin, b.origin);
    assert.notEqual(a.context, b.context);
    assert.deepEqual(await storage(second.active), [null, null]);
    await second.active.getByRole("button").click();
    assert.deepEqual(await storage(second.active), ["full", "15"]);

    const old = await a.page.evaluateHandle(() => receipt());
    assert.ok(await old.evaluate(valid => valid()));
    await missing(a, "PublicationRestriction");
    assert.ok(first.active.isDetached() && !a.files.size);
    const left = ticks;
    assert.ok(left > 0);
    await delay(250);
    assert.equal(ticks, left);
    await checkContainer(a);
    assert.ok(!await old.evaluate(valid => valid()));
    await old.dispose();
    const otherTicks = await b.page.evaluate(() => ticks);
    await a.stop("revoke");
    const revoked = ticks;
    assert.ok(revoked > left);
    await delay(250);
    assert.equal(ticks, revoked);
    assert.ok(await b.page.evaluate(() => ticks) > otherTicks);
    console.log({ left, revoked, after: ticks });
    await checkReopen(browser, a.origin);
    await b.stop();
    await checkReopen(browser, b.origin);
    assert.equal(a.requests.filter(([type]) => type === "script").length, 2);
  } finally {
    await Promise.all([a.stop(), b.stop()]);
  }

  const limited = await openAtlas(browser, path, { optIn: true, limitMs: 1200 });
  try {
    const { active } = await limited.show(0);
    await active.getByRole("button").click();
    assert.deepEqual(await storage(active), ["full", "15"]);
    await limited.context.waitForEvent("close");
    assert.equal(await limited.stop(), "limit");
    assert.equal(limited.files.size, 0);
    await checkReopen(browser, limited.origin);
  } finally {
    await limited.stop();
  }
}

const browser = await chromium.launch({ headless: true });
try {
  console.log({ chromium: browser.version() });
  await fallback(browser, "DisabledByUser");
  if (choice) {
    await fallback(browser, "UnverifiedIsolation", { optIn: true });
    await verify(browser);
    await fallback(browser, "Denied", { optIn: true, granted: false });
    await exercise(browser);
  }
  assert.equal(browser.contexts().length, 0);
  console.log(choice ? "PASS: pinned atlas only; FXL spine and reflow container." : "STATIC ONLY: scripts disabled.");
} finally {
  await browser.close();
}
