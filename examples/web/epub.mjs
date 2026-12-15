import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { crc32 } from "node:zlib";
import { fonts, franky, orientations, supplement } from "./epub-paint.mjs";

async function select(frame, target, restored = false) {
  return frame.evaluate(({ target, restored }) => {
    const map = window.sourceMap ??= new CfiMap(document.documentElement, chapter);
    const point = (path, bias) => ({ occurrence: chapter.occurrence, resource: chapter.resource,
      unit: "Utf16CodeUnit", node_path: path.slice(0, -1), offset: path.at(-1), bias });
    const projected = map.project(point(target.start, "After"), point(target.end, "Before"));
    // After the initial save, use the actual range restored by the reader,
    // matching both endpoints (not just the repeated text in the columns).
    const range = restored ? [...CSS.highlights.get("hebi")].find(r =>
      r.compareBoundaryPoints(Range.START_TO_START, projected) === 0 &&
      r.compareBoundaryPoints(Range.END_TO_END, projected) === 0) : projected;
    if (!range) throw Error(`missing source range ${JSON.stringify(target)}`);
    const selection = getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    const { start, end } = map.read(selection.getRangeAt(0));
    // Probe both edges, including ranges that cross nodes and columns.
    function edge(expected, first) {
      const letter = range.cloneRange();
      if (first) letter.setEnd(letter.startContainer, letter.startOffset + 1);
      else letter.setStart(letter.endContainer, letter.endOffset - 1);
      map.reveal(letter);
      const geometry = map.geometry(letter);
      const [x, y, w, h] = geometry.rects[0];
      const vertical = getComputedStyle(letter.startContainer.parentElement).writingMode.startsWith("vertical");
      const fraction = first ? .2 : .8;
      const xy = [x + w * (vertical ? .5 : fraction), y + h * (vertical ? fraction : .5)];
      const hit = geometry.hit(...xy)?.start;
      if (!w || !h || hit?.offset !== expected.offset || String(hit.node_path) !== String(expected.node_path))
        throw Error(`caret missed ${JSON.stringify({ expected, hit, xy, rect: geometry.rects[0] })}`);
      return { path: [...hit.node_path, hit.offset], xy, rect: geometry.rects[0], scroll: [scrollX, scrollY] };
    }
    const a = edge(start, true), b = edge(end, false);
    return { hit: { occurrence: start.occurrence, start: a.path, end: b.path,
      text: selection.toString().replace(/\n+/g, "\n") }, geometry: [a, b] };
  }, { target, restored });
}

async function lateFont(frame) {
  const font = readFileSync(new URL("../../assets/fonts/LiberationSans-Regular.ttf", import.meta.url));
  return frame.evaluate(async base64 => {
    const map = new CfiMap(document.documentElement, chapter);
    const style = document.createElement("style");
    style.textContent = "body, body * { font-family: HebiLate, 'Liberation Mono', IPAGothic, monospace !important; }";
    document.head.append(style);
    const range = document.createRange();
    range.selectNodeContents(document.querySelector("p"));
    map.reveal(range);
    const paint = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    await paint();
    const before = map.geometry(range);
    const [x, y, w, h] = before.rects[0];
    const probe = () => before.hit(x + w / 2, y + h / 2);
    if (probe()?.kind !== "source") throw Error("fallback geometry not hittable");
    const bytes = Uint8Array.from(atob(base64), c => c.charCodeAt(0));
    const url = URL.createObjectURL(new Blob([bytes], { type: "font/ttf" }));
    const face = new FontFace("HebiLate", `url('${url}')`);
    document.fonts.add(face);
    await face.load();
    await document.fonts.ready;
    await paint();
    URL.revokeObjectURL(url);
    const after = map.geometry(range);
    if (String(after.rects) === String(before.rects)) throw Error("font did not reflow");
    if (probe() !== null) throw Error("accepted stale geometry");
    return { before: before.rects, after: after.rects };
  }, font.toString("base64"));
}

// Infer the inline axis from consecutive letters and the block direction
// from a later line. The short RTL paragraph needs its next sibling.
async function flow(frame, selector, sibling = false) {
  return frame.evaluate(({ selector, sibling }) => {
    function center(text, offset) {
      const r = document.createRange();
      r.setStart(text, offset);
      r.setEnd(text, offset + 1);
      const { x, y, width, height } = r.getBoundingClientRect();
      if (!width || !height) throw Error("no laid-out glyph");
      return [x + width / 2, y + height / 2];
    }
    const p = document.querySelector(selector), text = p.firstChild;
    const a = center(text, 0), b = center(text, 1);
    const c = sibling ? center(p.nextElementSibling.firstChild, 0) : center(text, text.length - 1);
    const horizontal = b[0] > a[0] && Math.abs(b[1] - a[1]) < 2;
    const vertical = b[1] > a[1] && Math.abs(b[0] - a[0]) < 2;
    if (!(horizontal && c[1] > a[1] + 10 || vertical && Math.abs(c[0] - a[0]) > 10))
      throw Error(`no advancing lines: ${[a, b, c]}`);
    const direction = horizontal ? "horizontal-tb" : c[0] < a[0] ? "vertical-rl" : "vertical-lr";
    return { direction, centers: [a, b, c] };
  }, { selector, sibling });
}

async function inspect({ page, chapter, position, request, turn, capture }, evidence) {
  const name = request.case;
  const pages = [], screen = {}, operation = {};
  assert.ok(await page.isDisabled("#prev"));
  async function visit() {
    const n = await position();
    pages.push(n);
    assert.equal(await chapter().evaluate(() => chapter.occurrence), n - 1);
    const visible = await page.evaluate(() => {
      const slots = [...document.querySelectorAll("article")];
      const active = document.querySelector("iframe").parentElement;
      const delta = active.getBoundingClientRect().x - document.querySelector("#strip").getBoundingClientRect().x;
      if (Math.abs(delta) > 2) throw Error("mounted slot is off screen");
      return slots.indexOf(active) + 1;
    });
    assert.equal(visible, n);
    if (n === await page.locator("article").count()) assert.ok(await page.isDisabled("#next"));
    if (name === "writing" && !evidence.flow[n - 1]) {
      evidence.flow.push(await flow(chapter(), "p:last-of-type"));
      await capture(`page-${n}`);
    }
  }
  evidence.flow = [];
  if (name === "rtl") {
    await turn("toc:1");
    evidence.slots = await page.$$eval("article", slots => slots.map((s, i) => [s.getBoundingClientRect().x, i + 1]));
    screen.slotsLeftToRight = [...evidence.slots].sort(([a], [b]) => a - b).map(([, n]) => n);
    evidence.flow.push(await flow(chapter(), "p", true));
    screen.textAxis = evidence.flow[0].direction.split("-")[0];
  }
  await visit();
  for (const action of request.actions) {
    if (action === "select:each-column") {
      evidence.flow.push(await flow(chapter(), "p:nth-of-type(2)"));
      const result = await orientations(page, chapter(), request.targets, select, capture);
      evidence.ink = result.ink;
      screen.columns = evidence.flow[0].direction;
      screen.glyphDegrees = result.glyphDegrees;
      operation.selectedPairs = result.selectedPairs;
    } else if (action.startsWith("select:")) {
      operation.selected = await chapter().evaluate(selector => {
        getSelection().selectAllChildren(document.querySelector(selector));
        return getSelection().toString();
      }, action === "select:list-item" ? "li" : "p");
    } else {
      await turn(action);
      await visit();
    }
  }
  if (name === "rtl" || name === "writing") operation.pages = pages;
  if (name === "rtl" || name === "mini") operation.tocTarget = await chapter().evaluate(() => chapter.resource);
  if (name === "writing") screen.lineDirections = evidence.flow.map(f => f.direction);
  if (name === "mini") Object.assign(screen, await chapter().evaluate(() => ({
    text: document.body.innerText.trim(), emphasis: document.querySelector("em").innerText })));
  if (name === "font") Object.assign(screen, await franky(page, chapter(), evidence));
  return { screen, operation };
}

function nestedTocEpub() {
  const entries = [
    ["mimetype", "application/epub+zip"],
    ["META-INF/container.xml", `<?xml version="1.0" encoding="utf-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="package.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>`],
    ["package.opf", `<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:5b0b6e82-9e5a-4f3b-8a6b-111111111111</dc:identifier>
    <dc:language>en</dc:language><dc:title>Nested TOC</dc:title>
    <meta property="dcterms:modified">2026-12-15T00:00:00Z</meta>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="ch2.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch3" href="ch3.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/><itemref idref="ch2"/><itemref idref="ch3"/></spine>
</package>`],
    ["nav.xhtml", `<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
  <head><title>Contents</title></head>
  <body>
    <nav epub:type="toc">
      <ol>
        <li>
          <a href="ch1.xhtml">Part 1</a>
          <ol>
            <li>
              <a href="ch1.xhtml#s1">Chapter 1.1</a>
              <ol>
                <li><a href="ch1.xhtml#s2">Section 1.1.1</a></li>
              </ol>
            </li>
            <li><a href="ch2.xhtml">Chapter 1.2</a></li>
          </ol>
        </li>
        <li><a href="ch3.xhtml">Part 2</a></li>
      </ol>
    </nav>
  </body>
</html>`],
    ["ch1.xhtml", `<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Part 1</title></head>
  <body>
    <h1>Part 1</h1>
    <p>Opening paragraph.</p>
    <h2 id="s1">Chapter 1.1</h2>
    ${"<p>Filler paragraph.</p>".repeat(30)}
    <h3 id="s2">Section 1.1.1</h3>
    <p>Deep section text.</p>
  </body>
</html>`],
    ["ch2.xhtml", `<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Chapter 1.2</title></head>
  <body><h1>Chapter 1.2</h1><p>Second chapter text.</p></body>
</html>`],
    ["ch3.xhtml", `<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Part 2</title></head>
  <body><h1>Part 2</h1><p>Third chapter text.</p></body>
</html>`],
  ];
  const local = [], central = [];
  let offset = 0;
  for (const [name, content] of entries) {
    const nameBuf = Buffer.from(name, "utf8");
    const dataBuf = Buffer.from(content, "utf8");
    const crc = crc32(dataBuf) >>> 0;
    const header = Buffer.alloc(30);
    header.writeUInt32LE(0x04034b50, 0);
    header.writeUInt16LE(20, 4);
    header.writeUInt32LE(crc, 14);
    header.writeUInt32LE(dataBuf.length, 18);
    header.writeUInt32LE(dataBuf.length, 22);
    header.writeUInt16LE(nameBuf.length, 26);
    local.push(header, nameBuf, dataBuf);
    const dir = Buffer.alloc(46);
    dir.writeUInt32LE(0x02014b50, 0);
    dir.writeUInt16LE(20, 4);
    dir.writeUInt16LE(20, 6);
    dir.writeUInt32LE(crc, 16);
    dir.writeUInt32LE(dataBuf.length, 20);
    dir.writeUInt32LE(dataBuf.length, 24);
    dir.writeUInt16LE(nameBuf.length, 28);
    dir.writeUInt32LE(offset, 42);
    central.push(dir, nameBuf);
    offset += header.length + nameBuf.length + dataBuf.length;
  }
  const cdSize = central.reduce((sum, buf) => sum + buf.length, 0);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(cdSize, 12);
  eocd.writeUInt32LE(offset, 16);
  return Buffer.concat([...local, ...central, eocd]);
}

async function tocHierarchy(page) {
  const tocPage = await page.context().newPage();
  try {
    await tocPage.goto(page.url());
    const file = { name: "nested-toc.epub", mimeType: "application/epub+zip", buffer: nestedTocEpub() };
    const waitReady = async () => {
      await tocPage.waitForFunction(() => ["ready", "error"].includes(document.body.dataset.state));
      assert.equal(await tocPage.getAttribute("body", "data-state"), "ready");
    };
    await tocPage.setInputFiles("#file", file);
    await waitReady();
    await tocPage.click("#contents");
    const dom = await tocPage.evaluate(() => {
      const toc = document.getElementById("toc");
      const lists = [...toc.querySelectorAll("ol")];
      const buttons = [...toc.querySelectorAll("button")];
      return {
        rootLists: toc.querySelectorAll(":scope > ol[role='list']").length,
        listCount: lists.length,
        allListRoles: lists.every(ol => ol.getAttribute("role") === "list"),
        listReset: lists.every(ol => {
          const s = getComputedStyle(ol);
          return s.listStyleType === "none" && s.marginTop === "0px" && s.paddingLeft === "0px";
        }),
        depth0: toc.querySelectorAll(":scope > ol > li").length,
        depth1: toc.querySelectorAll(":scope > ol > li > ol > li").length,
        depth2: toc.querySelectorAll(":scope > ol > li > ol > li > ol > li").length,
        items: buttons.map(b => [b.textContent, b.style.paddingInlineStart, b.getAttribute("aria-current")]),
      };
    });
    assert.equal(dom.rootLists, 1);
    assert.equal(dom.listCount, 3);
    assert.equal(dom.allListRoles, true);
    assert.equal(dom.listReset, true);
    assert.equal(dom.depth0, 2);
    assert.equal(dom.depth1, 2);
    assert.equal(dom.depth2, 1);
    assert.deepEqual(dom.items, [
      ["Part 1", "", "location"],
      ["Chapter 1.1", "2em", null],
      ["Section 1.1.1", "3em", null],
      ["Chapter 1.2", "2em", null],
      ["Part 2", "", null],
    ]);
    assert.equal(await tocPage.locator("#toc").getByRole("list").count(), 3);
    assert.equal(await tocPage.locator("#toc").getByRole("listitem").count(), 5);
    const cdp = await tocPage.context().newCDPSession(tocPage);
    try {
      const { nodes } = await cdp.send("Accessibility.getFullAXTree");
      const byId = new Map(nodes.map(n => [n.nodeId, n]));
      const nav = nodes.find(n => n.role?.value === "navigation" && n.name?.value === "目录");
      assert.ok(nav, "missing TOC navigation node in AXTree");
      const collect = (id, role) => {
        const node = byId.get(id);
        if (!node) return 0;
        let count = node.role?.value === role ? 1 : 0;
        for (const child of node.childIds ?? []) count += collect(child, role);
        return count;
      };
      assert.equal(collect(nav.nodeId, "list"), 3);
      assert.equal(collect(nav.nodeId, "listitem"), 5);
    } finally {
      await cdp.detach();
    }
    await tocPage.locator("#toc button").nth(2).click();
    await waitReady();
    await tocPage.click("#contents");
    assert.equal(await tocPage.locator("#toc [aria-current='location']").textContent(), "Section 1.1.1");
    assert.equal(await tocPage.locator("#toc [aria-current]").count(), 1);
    await tocPage.reload();
    await tocPage.setInputFiles("#file", file);
    await waitReady();
    await tocPage.click("#contents");
    assert.equal(await tocPage.locator("#toc [aria-current='location']").textContent(), "Section 1.1.1");
    await tocPage.click("#close");
  } finally {
    await tocPage.close();
  }
}

export async function epub(driver) {
  const { page, chapter, position, request, turn, open, save, ready, capture, hits } = driver;
  if (["fxl", "idpf", "idpf-bis"].includes(request.case)) return supplement(driver);
  if (request.case === "mini") await tocHierarchy(page);
  const evidence = { layouts: {} };
  const { screen, operation } = await inspect(driver, evidence);
  const savedPage = await position();
  const count = occurrence => request.targets.filter(t => t.occurrence === occurrence).length;
  const highlights = n => chapter().waitForFunction(n => CSS.highlights.get("hebi")?.size === n, n);
  await chapter().evaluate(() => getSelection().removeAllRanges());
  await page.waitForSelector("#mark:disabled");
  let frameSha256;
  const used = new Set();

  for (const phase of request.phases) {
    if (phase === "fontSize") await turn("more");
    if (phase === "viewport") {
      const confirms = await page.evaluate(() => trace.confirmed);
      await page.setViewportSize({ width: 470, height: 820 });
      await page.waitForFunction(n => trace.confirmed > n, confirms);
      await ready();
    }
    if (phase === "reopen") {
      await page.reload();
      await open();
      assert.equal(await position(), savedPage);
      assert.equal(await page.textContent("#stats"), `${request.targets.length} 条高亮`);
      assert.equal(await page.textContent("#notice"), "已恢复进度");
      await highlights(count(savedPage - 1));
      await capture("reopen");
    }
    hits[phase] = [];
    const layouts = evidence.layouts[phase] = [];
    for (const t of request.targets) {
      if (await position() !== t.occurrence + 1) await turn(`toc:${t.occurrence + 1}`);
      if (layouts.at(-1)?.occurrence !== t.occurrence) {
        const frame = chapter();
        if (phase !== "initial") await highlights(count(t.occurrence));
        const reflow = phase === "fontLoad" ? await lateFont(frame) : undefined;
        const layout = await frame.evaluate(() => ({ occurrence: chapter.occurrence, resource: chapter.resource,
          viewport: [innerWidth, innerHeight], dpr: devicePixelRatio, size: parseFloat(getComputedStyle(document.body).fontSize) }));
        const painted = await fonts(page, request.case === "font" ? "li" : "body");
        if (reflow) assert.ok(painted.some(f => f.isCustomFont && f.postScriptName.startsWith("LiberationSans")));
        for (const f of painted) used.add(f.postScriptName);
        const initial = evidence.layouts.initial[layouts.length];
        if (phase === "fontSize") assert.ok(layout.size > initial.size);
        if (phase === "viewport") assert.ok(layout.viewport[0] < initial.viewport[0]);
        layouts.push({ ...layout, painted, reflow, anchors: [] });
      }
      const { hit, geometry } = await select(chapter(), t, phase !== "initial");
      hits[phase].push(hit);
      layouts.at(-1).anchors.push(geometry);
      if (phase === "initial") {
        await save(hits[phase].length);
        await highlights(layouts.at(-1).anchors.length);
      }
    }
    assert.deepEqual(hits[phase], hits.initial);
    await turn(`toc:${savedPage}`);
    await highlights(count(savedPage - 1));
    frameSha256 ??= await capture("saved");
  }
  return { screen, operation, frameSha256, evidence, font: [...used].join(", ") };
}
