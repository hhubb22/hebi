// Inspect the compositor's actual output, not just CSS and FontFace.status.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";

export async function fonts(page, selector) {
  const cdp = await page.context().newCDPSession(page);
  try {
    await cdp.send("DOM.enable");
    await cdp.send("CSS.enable");
    const { root } = await cdp.send("DOM.getDocument", { depth: -1, pierce: true });
    const frame = node => node.contentDocument || node.children?.map(frame).find(Boolean);
    const { nodeId } = await cdp.send("DOM.querySelector", { nodeId: frame(root).nodeId, selector });
    const { fonts } = await cdp.send("CSS.getPlatformFontsForNode", { nodeId });
    assert.ok(fonts.length && fonts.every(f => f.glyphCount > 0));
    return fonts;
  } finally {
    await cdp.detach();
  }
}

// Inspect only the bytes delivered to the opaque frame, not the worker input.
async function fontAsset(frame) {
  return frame.evaluate(async () => {
    const assets = Object.values(chapter.assets).filter(a => a.type.startsWith("font/"));
    if (!assets.length) return null;
    if (assets.length !== 1) throw Error("ambiguous font");
    const [{ start, end }] = assets;
    const bytes = assetBytes.slice(start, end);
    const hash = await crypto.subtle.digest("SHA-256", bytes);
    const sha256 = Array.from(new Uint8Array(hash), b => b.toString(16).padStart(2, "0")).join("");
    const directory = new DataView(bytes.buffer);
    const tables = Array.from({ length: directory.getUint16(4) }, (_, i) => {
      const at = 12 + 16 * i;
      const offset = directory.getUint32(at + 8), length = directory.getUint32(at + 12);
      if (!length || offset + length > bytes.length) throw Error("bad SFNT table");
      return String.fromCharCode(...bytes.subarray(at, at + 4));
    });
    return { sha256, outlines: tables.find(t => ["glyf", "CFF ", "CFF2"].includes(t)) };
  });
}

export async function franky(page, frame, evidence) {
  evidence.listFonts = await fonts(page, "li");
  assert.ok(evidence.listFonts.some(f => f.isCustomFont && f.postScriptName === "FRANKYTOYSRUS"));
  evidence.asset = await fontAsset(frame);
  const dir = new URL("../../knowledge/data_room/raw/epub/epub-tests/tests/cnt-css-fonts_ot/EPUB/fonts/", import.meta.url);
  const file = readdirSync(dir).find(name =>
    createHash("sha256").update(readFileSync(new URL(name, dir))).digest("hex") === evidence.asset.sha256);
  assert.ok(file, "painted font does not match a source member");
  return { paintedFont: `EPUB/fonts/${file}`, outlines: evidence.asset.outlines };
}

// Decode a real iframe screenshot in the host. No data: permission is needed
// in the chapter. Use CSS pixels so the sample coordinates are DOM rectangles.
export async function sample(page, points) {
  const png = await page.locator("iframe").screenshot({ scale: "css" });
  return page.evaluate(async ({ png, points }) => {
    const image = new Image();
    image.src = `data:image/png;base64,${png}`;
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = image.width;
    canvas.height = image.height;
    const ctx = canvas.getContext("2d");
    ctx.drawImage(image, 0, 0);
    if (points) return points.map(([x, y]) => [...ctx.getImageData(x, y, 1, 1).data].slice(0, 3));

    // Both reference glyphs (テ, T) have a top bar. Isolate the selected
    // ink, then measure its coverage on the top and clockwise right edges.
    const { data, width, height } = ctx.getImageData(0, 0, image.width, image.height);
    const rows = Array(height).fill(0), cols = Array(width).fill(0);
    for (let i = 0; i < data.length; i += 4) {
      if (data[i] - data[i + 1] <= 100) continue;
      cols[i / 4 % width]++;
      rows[Math.floor(i / 4 / width)]++;
    }
    const x = cols.findIndex(Boolean), y = rows.findIndex(Boolean);
    const w = cols.findLastIndex(Boolean) + 1 - x, h = rows.findLastIndex(Boolean) + 1 - y;
    const top = Math.max(...rows.slice(y, y + Math.ceil(h / 4))) / w;
    const right = Math.max(...cols.slice(x + Math.floor(w * .75), x + w)) / h;
    if (w < 6 || h < 6 || Math.max(top, right) < .55 || Math.abs(top - right) < .15)
      throw Error(`ambiguous glyph ink: ${[x, y, w, h, top, right]}`);
    return { bounds: [x, y, w, h], top, right, degrees: top > right ? 0 : 90 };
  }, { png: png.toString("base64"), points });
}

export async function orientations(page, frame, targets, select, capture) {
  const style = await frame.addStyleTag({ content: "::selection { color: red; background: transparent; }" });
  const glyphDegrees = [], selectedPairs = [], ink = [];
  for (let i = 0; i < targets.length; i += 2) {
    const pair = [], angles = [];
    for (const target of targets.slice(i, i + 2)) {
      const { hit, geometry } = await select(frame, target);
      const glyph = await sample(page);
      const [x, y, w, h] = glyph.bounds, [left, top, width, height] = geometry[0].rect;
      assert.ok(x + w / 2 >= left && x + w / 2 < left + width && y + h / 2 >= top && y + h / 2 < top + height);
      ink.push(glyph);
      pair.push(hit.text);
      angles.push(glyph.degrees);
    }
    selectedPairs.push(pair.join(""));
    glyphDegrees.push(angles);
    await capture(`column-${selectedPairs.length}`);
  }
  await style.evaluate(el => el.remove());
  return { selectedPairs, glyphDegrees, ink };
}

async function fixed(page, frame, right) {
  const view = await frame.evaluate(() => {
    const root = document.documentElement.getBoundingClientRect();
    const body = document.body.getBoundingClientRect();
    return { slot: chapter.slot, viewport: chapter.viewport, frame: [innerWidth, innerHeight],
      page: [root.x, root.y, root.width, root.height], body: [body.width, body.height],
      text: document.querySelector("p").innerText };
  });
  assert.deepEqual(view.viewport, [900, 600]);
  assert.equal(view.slot, right ? "Right" : null);
  const [width, height] = view.frame, [x, y, w, h] = view.page;
  const scale = Math.min(width / (right ? 1800 : 900), height / 600);
  assert.ok(Math.abs(x - (right ? width / 2 : (width - w) / 2)) < 1 && Math.abs(2 * y + h - height) < 1);
  assert.ok(Math.abs(w / scale - 900) < 1 && Math.abs(h / scale - 600) < 1);
  assert.ok(Math.abs(view.body[0] / scale - 1200) < 1, "body was resized instead of clipped");
  const outsideX = right ? x - w / 2 : x + w + 4;
  assert.ok(outsideX > 0 && outsideX < width && outsideX < x + view.body[0]);
  const mid = y + h / 2;
  const [inside, outside, paper] = await sample(page, [[x + w - 5, mid], [outsideX, mid], [1, 1]]);
  assert.deepEqual(inside, right ? [152, 251, 152] : [255, 182, 193]);
  assert.deepEqual(outside, paper);
  assert.notDeepEqual(inside, outside);
  const point = await frame.evaluate(outsideX => {
    const map = new CfiMap(document.documentElement, chapter);
    const r = document.querySelector("p").getBoundingClientRect();
    const y = r.y + r.height / 2;
    if (map.hit(outsideX, y) !== null) throw Error("hit outside page viewport");
    return map.hit(r.x + r.width / 2, y)?.start;
  }, outsideX);
  assert.ok(point?.node_path);
  const painted = await fonts(page, "p");
  assert.ok(painted.some(f => f.isCustomFont && f.postScriptName === "STIXTwoText-Regular"));
  return { ...view, inside, outside, point, fonts: painted };
}

export async function supplement({ page, chapter, request, turn, capture }) {
  if (request.case === "fxl") {
    const first = await fixed(page, chapter(), true);
    const frameSha256 = await capture("right");
    await turn("next");
    const second = await fixed(page, chapter(), false);
    assert.notEqual(first.text, second.text);
    await capture("clip");
    return { screen: first, operation: { next: second }, frameSha256, font: first.fonts[0].postScriptName };
  }
  const frame = chapter();
  const painted = await fonts(page, "q");
  const asset = await fontAsset(frame);
  const image = await frame.evaluate(() => {
    const img = document.querySelector("img");
    if (!img.src.startsWith("blob:") || !img.naturalWidth) throw Error("missing reference image");
    return [img.naturalWidth, img.naturalHeight];
  });
  if (request.case === "idpf") {
    assert.equal(asset.sha256, "c2f345d8def97a3decaa32505b59cf060769da3845dec8629a9fc1f7de0600fe");
    assert.ok(painted.some(f => f.isCustomFont && f.postScriptName === "Lobster-Regular"));
  } else {
    assert.equal(asset, null);
    assert.ok(painted.every(f => !f.isCustomFont && !/lobster/i.test(f.postScriptName)));
  }
  return { screen: { painted, image }, operation: { asset }, frameSha256: await capture("quote"),
    font: painted.map(f => f.postScriptName).join(", ") };
}
