// Offline round trip: Rust writes the control and separately reopens its bytes.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";

const folder = mkdtempSync(join(tmpdir(), "hebi-cfi-"));
const args = ["run", "--quiet", "--locked", "--example", "cfi", "--", join(folder, "sky.epub")];
function open(occurrence, input = null) {
  return JSON.parse(execFileSync("cargo", [...args, String(occurrence)], { input: JSON.stringify(input) }));
}

async function view(page, projection, width, font) {
  await page.setViewportSize({ width, height: 600 });
  const result = await page.evaluate(({ projection, font }) => {
    function check(ok, message) {
      if (!ok) throw new Error(message);
    }
    const { xhtml, start, end } = projection;
    const xml = new DOMParser().parseFromString(xhtml, "application/xhtml+xml");
    const root = document.importNode(xml.documentElement, true);
    document.replaceChild(root, document.documentElement);
    document.body.style.font = `${font}px/1.5 monospace`;
    check(!window.previous?.project(start, end), "detached mount still usable");
    const map = window.previous = new CfiMap(root, projection);
    const original = map.project(start, end);
    const prefix = original.startContainer;
    check(original.toString() === "Blue 🌙 moon", "wrong source range");
    check(!map.split(prefix, start.offset - 2), "split surrogate accepted");
    for (const invalid of [{ occurrence: 1 - start.occurrence }, { offset: start.offset - 2 },
      { resource: "elsewhere" }, { unit: "UnicodeScalar" }, { node_path: [0] }]) {
      check(!map.project({ ...start, ...invalid }, end), "invalid coordinate accepted");
    }

    // Split the same source node twice, change its DOM ancestry and inject a
    // duplicate string. Neither paths in the modified DOM nor text search work.
    const first = map.split(prefix, start.offset);
    const rest = map.split(first, 2);
    const mark = document.createElement("mark");
    rest.before(mark);
    mark.append(rest);
    const fake = document.createElement("span");
    fake.textContent = "Blue 🌙 moon ";
    prefix.before(fake);
    const before = map.project({ ...start, bias: "Before" });
    check(before.startContainer === prefix && before.startOffset === prefix.length, "wrong before bias");
    check(map.read(before, "Before").start.bias === "Before", "lost point bias");
    const range = map.project(start, end);
    check(range.startContainer === first && !range.startOffset, "wrong after bias");
    const selection = getSelection();
    selection.setBaseAndExtent(range.endContainer, range.endOffset, range.startContainer, 0);
    const reverse = map.read(selection.getRangeAt(0));
    check(selection.toString() === "Blue 🌙 moon", "wrong selection");
    const letter = document.createRange();
    letter.setStart(first, 0);
    letter.setEnd(first, 1);
    const { x, y, width, height } = letter.getBoundingClientRect();
    check(width > 0 && height > 0, "no painted glyph");
    const hit = map.hit(x + width * 0.2, y + height / 2);

    const dynamic = document.createRange();
    dynamic.selectNodeContents(fake.firstChild);
    const local = map.read(dynamic);
    check(local.kind === "session" && local.range.toString() === dynamic.toString() &&
      !("start" in local), "injected copy leaked a source anchor");
    const clone = rest.cloneNode();
    rest.replaceWith(clone);
    check(range.toString() === "Blue 🌙 moon", "replacement changed visible text");
    check(map.read(range).kind === "session" && !map.project(start, end), "unmapped interior accepted");
    return { reverse, hit, rect: [x, y, width, height] };
  }, { projection, font });
  const { start, end, occurrence } = projection;
  assert.deepEqual(result.reverse, { kind: "source", start, end });
  assert.deepEqual(result.hit, { kind: "source", start, end: null });
  console.log({ occurrence, width, font, rect: result.rect, hit: result.hit.start.offset });
  return result;
}

let browser;
try {
  execFileSync("cargo", args);
  const first = open(0), second = open(1);
  assert.notDeepEqual(first.wire, second.wire);
  browser = await chromium.launch({ channel: process.env.HEBI_BROWSER, headless: true });
  console.log({ browser: browser.version() });
  const page = await browser.newPage({ offline: true });
  await page.addScriptTag({ path: fileURLToPath(new URL("cfi-map.js", import.meta.url)) });
  await view(page, first.projection, 800, 16);
  const wide = await view(page, second.projection, 800, 16);
  const narrow = await view(page, second.projection, 240, 16);
  const large = await view(page, second.projection, 240, 26);
  assert.ok(narrow.rect[1] > wide.rect[1] && large.rect[3] > narrow.rect[3]);
  const reopened = open(1, { wire: second.wire, start: large.reverse.start,
    end: large.reverse.end, hit: large.hit.start });
  assert.deepEqual(reopened.wire, second.wire);
  await view(page, reopened.projection, 480, 20);
  console.log("CFI: exact reopen; split, selection, hit and session-only controls passed.");
} finally {
  await browser?.close();
  rmSync(folder, { recursive: true });
}
