// Read the actual presentation and the reply for the same displayed frame.
import assert from "node:assert/strict";

const text = glyphs => glyphs.map(g => g.char).join("");
const center = ([a, , b]) => a.map((v, i) => (v + b[i]) / 2);
const project = ({ matrix: [a, b, c, d, e, f] }, [x, y]) => [a * x + c * y + e, b * x + d * y + f];

async function frame(page) {
  return page.evaluate(() => {
    const canvas = document.querySelector("canvas");
    const { width, height } = canvas;
    const pixels = canvas.getContext("2d").getImageData(0, 0, width, height).data;
    if (!pixels.some(v => v < 255)) throw Error("blank canvas");
    if (trace.pdf.width !== width || trace.pdf.height !== height) throw Error("stale surface");
    return trace.pdf;
  });
}

// Measure the two strokes and rectangle in the initial raster, before zoom.
async function paths(page) {
  return page.evaluate(() => {
    const canvas = document.querySelector("canvas"),
      ctx = canvas.getContext("2d");
    const [s, , , , , bottom] = trace.pdf.matrix;
    const { width, height } = canvas;
    const data = ctx.getImageData(0, 0, width, height).data;
    const rgb = (x, y) => {
      const n = (Math.floor(y) * width + Math.floor(x)) * 4;
      return (data[n] << 16) | (data[n + 1] << 8) | data[n + 2];
    };
    const xs = [],
      ys = [],
      runs = [];
    let l = width,
      r = 0,
      top = height,
      b = 0;
    for (let y = 0; y < bottom / 2; y++) {
      for (let x = 0; x < width; x++) {
        if (rgb(x, y) === 0x80bfff) {
          l = Math.min(l, x);
          r = Math.max(r, x + 1);
          top = Math.min(top, y);
          b = Math.max(b, y + 1);
        }
        if (rgb(x, y) !== 0) continue;
        if (y === Math.floor(bottom - 280 * s)) xs.push(x);
        if (x === Math.floor(151 * s)) ys.push(y);
      }
    }
    const y = (ys[0] + ys.at(-1) + 1) / 2;
    for (let i = xs[0] - 2; i < width; i++) {
      if ((rgb(i, y) === 0) !== (rgb(i - 1, y) === 0)) runs.push(i);
    }
    const x = (xs[0] + xs.at(-1) + 1) / 2;
    let start = 0;
    while (start < height && rgb(x, start) !== 0) start++;
    const sample = (x, y) => rgb(x * s, bottom - y * s);
    return {
      line: [x, bottom - y, x, bottom - start].map(n => Math.round(n / s)),
      dash: [runs[3] - runs[2], runs[4] - runs[3]].map(n => Math.round(n / s)),
      blueRect: [l / s - 0.5, (bottom - b) / s - 0.5, (r - l) / s + 1, (b - top) / s + 1].map(Math.round),
      grayCurve: sample(350, 366) === 0xb3b3b3 && sample(310, 366) === 0xffffff && sample(310, 321) === 0xb3b3b3,
    };
  });
}

async function click(page, point) {
  const [x, y] = await page.evaluate(([x, y]) => {
    const stage = document.querySelector("#stage"),
      c = document.querySelector("canvas");
    const dx = (x * c.clientWidth) / c.width,
      dy = (y * c.clientHeight) / c.height;
    stage.scrollLeft = dx - stage.clientWidth / 2;
    stage.scrollTop = dy - stage.clientHeight / 2;
    const r = c.getBoundingClientRect();
    trace.lookup = null;
    return [r.left + (x * r.width) / c.width, r.top + (y * r.height) / c.height];
  }, point);
  await page.mouse.click(x, y);
}

async function glyphHit(page, data, target) {
  const { glyphs } = data;
  async function hit(index) {
    const glyph = glyphs.find(
      g => g.index === index && g.stream === target.stream && g.mcid === (target.mcid ?? null),
    );
    await click(page, center(glyph.quad));
    await page.waitForFunction(() => trace.lookup);
    return page.evaluate(() => trace.lookup.range.start);
  }
  const start = await hit(target.glyphs[0]),
    end = await hit(target.glyphs[1] - 1);
  const first = glyphs[start],
    last = glyphs[end];
  return {
    page: data.page,
    stream: first.stream,
    ...(first.mcid == null ? {} : { mcid: first.mcid }),
    glyphs: [first.index, last.index + 1],
    origin: first.origin.map(n => Number(n.toFixed(3))),
    text: text(glyphs.slice(start, end + 1)),
  };
}

async function destination(page, data, index) {
  const entry = data.details.outline[index];
  await page.click("#contents");
  await page.locator("#outline button").nth(index).click();
  const dot = await page.locator("#destination").boundingBox();
  const rect = await page.locator("canvas").first().boundingBox();
  const [x, y] = project(data, entry.xyz);
  assert.ok(Math.abs((dot.x + dot.width / 2 - rect.x) * data.dpr - x) <= 1);
  assert.ok(Math.abs((dot.y + dot.height / 2 - rect.y) * data.dpr - y) <= 1);
  return {
    page: data.page,
    outline: entry.outline,
    xyz: entry.xyz,
    text: await page.getAttribute("#destination", "title"),
  };
}

async function figure(page, data) {
  const item = data.details.figures[0];
  await click(page, project(data, center(item.quad)));
  const [text, alt] = await page.locator("#detail p").allTextContents();
  const bbox = [...item.quad[0], ...item.quad[2]].map(n => Number(n.toFixed(3)));
  return { page: data.page, structure: item.structure, mcid: item.mcid, bbox, text, alt };
}

async function query(page, value) {
  await page.fill("#query", value);
  await page.evaluate(() => {
    trace.lookup = null;
  });
  await page.press("#query", "Enter");
  await page.waitForFunction(() => trace.lookup);
  const { range, matches } = await page.evaluate(() => trace.lookup);
  return { matches, selection: range && text((await frame(page)).glyphs.slice(range.start, range.end)) };
}

async function checkOverlay(page, value, selected) {
  const { marked, enabled } = await page.evaluate(() => {
    const ctx = document.querySelector("#overlay").getContext("2d");
    const marked = trace.pdf.glyphs.filter(
      ({ quad: [a, , b] }) => ctx.getImageData((a[0] + b[0]) / 2, (a[1] + b[1]) / 2, 1, 1).data[3] > 0,
    );
    return { marked, enabled: !document.querySelector("#mark").disabled };
  });
  assert.equal(enabled, selected);
  assert.equal(text(marked).replaceAll(" ", ""), value.replaceAll(" ", ""));
}

export async function pdf({ page, request, turn, open, close, save, ready, capture, hits }) {
  const { case: key, actions, targets } = request;
  const first = await frame(page),
    { details, glyphs } = first;
  assert.ok(await page.isDisabled("#prev"));
  assert.equal(await page.isDisabled("#next"), key !== "multipage");
  let screen, operation, saved;
  if (key === "multipage") {
    const texts = [text(glyphs)],
      pageObjects = [first.page];
    for (const action of actions) {
      await turn(action);
      assert.ok(await page.isDisabled(action === "next" ? "#next" : "#prev"));
      const current = await frame(page);
      pageObjects.push(current.page);
      texts.push(text(current.glyphs));
    }
    screen = { texts };
    operation = { pageObjects };
  } else if (key === "annotation") {
    const { appearance, rect } = details.notes[0];
    const popups = [];
    for (const action of actions) {
      const point = project(first, action.slice(4).split(",").map(Number));
      await click(page, point);
      const popup = await page.evaluate(() => document.querySelector("#detail p")?.textContent ?? null);
      popups.push(popup);
      if (popup) {
        const rgb = await page.evaluate(
          ([x, y]) =>
            Array.from(
              document.querySelector("canvas").getContext("2d").getImageData(x, y, 1, 1).data.slice(0, 3),
            ),
          point,
        );
        screen = { appearance, rgb, rect };
        await capture("popup");
      }
    }
    operation = { popups };
  } else if (key === "utf8") {
    const title = await page.textContent("#title");
    const heading = text(glyphs.filter(g => g.mcid === 0));
    const outlineTop = [];
    for (const action of actions.slice(0, -1)) {
      const dest = await destination(page, first, Number(action.slice(4)) - 1);
      outlineTop.push(dest.xyz[1]);
    }
    await capture("outline");
    const item = details.figures[0];
    const ink = await page.evaluate(
      ([a, b]) => {
        const ctx = document.querySelector("canvas").getContext("2d");
        const { data } = ctx.getImageData(a[0], b[1], b[0] - a[0], a[1] - b[1]);
        return new Set(data).size;
      },
      [project(first, item.quad[0]), project(first, item.quad[2])],
    );
    assert.ok(ink > 10, "missing image pixels");
    const { structure } = await figure(page, first);
    screen = { title, image: item.image, heading };
    operation = { outlineTop, figureStructure: structure };
    await capture("figure");
    await page.click("#detail button");
  } else {
    screen = { text: text(glyphs) };
    const [current, old] = actions.map(action => action.slice(7));
    const { selection, matches } = await query(page, current);
    assert.equal(matches, 1);
    saved = selection;
    await save();
    if (key === "simple") {
      Object.assign(screen, await paths(page));
      operation = { streams: details.streams.map(s => s.id), selection };
    } else if (key === "incremental") {
      operation = {
        version: details.version,
        streamOffset: details.streams.find(s => s.id === glyphs[0].stream).offset,
        searchCounts: [matches, (await query(page, old)).matches],
      };
    } else {
      assert.deepEqual([first.header, first.startxref], [656, 4248]);
      operation = { physicalXref: first.physicalXref, selection };
    }
  }
  const frameSha256 = await capture("saved");
  for (const phase of request.phases) {
    if (phase === "zoom") {
      await turn("more");
      assert.ok((await frame(page)).width > first.width);
    }
    if (phase === "rotate") {
      await turn("rotate");
      const rotated = await frame(page);
      assert.equal(rotated.width < rotated.height, first.width > first.height);
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("Emulation.setDeviceMetricsOverride", {
        width: 960,
        height: 720,
        deviceScaleFactor: 2,
        mobile: false,
      });
      await page.waitForFunction(() => trace.pdf.dpr === 2);
      await ready();
      assert.ok((await frame(page)).height > rotated.height);
      await capture("rotate", cdp);
      assert.equal(await page.evaluate(() => devicePixelRatio), 2);
    }
    if (phase === "reopen") {
      await close();
      await page.reload();
      await open();
      assert.equal(await page.textContent("#notice"), "已恢复进度");
      if (saved) assert.equal(await page.textContent("#stats"), "1 条高亮");
    }
    if (saved) await checkOverlay(page, saved, phase === "zoom" || phase === "rotate");
    hits[phase] = [];
    let data = await frame(page);
    for (const t of targets) {
      if (t.page !== data.page) {
        await turn("next");
        data = await frame(page);
      }
      let result;
      if (t.glyphs) result = await glyphHit(page, data, t);
      else if (t.annotation) {
        const note = data.details.notes[0];
        await click(page, project(data, center(note.quads[0])));
        result = {
          page: data.page,
          annotation: note.annotation,
          quad: note.quads[0].flat(),
          text: await page.textContent("#detail p"),
        };
        await page.keyboard.press("Escape");
      } else if (t.outline) {
        result = await destination(
          page,
          data,
          data.details.outline.findIndex(e => e.outline === t.outline),
        );
      } else {
        result = await figure(page, data);
        await page.keyboard.press("Escape");
      }
      hits[phase].push(result);
    }
    if (saved) assert.equal((await query(page, saved)).selection, saved);
    if (key === "multipage") await turn("previous");
  }
  if (key === "offset" || key === "multipage") {
    await page.evaluate(() => {
      for (const id of ["rotate", "more", "rotate"]) document.getElementById(id).click();
    });
    await ready();
    const latest = await frame(page);
    assert.ok(latest.width > latest.height && latest.glyphs[0].quad[0][0] > latest.width / 2);
    if (saved) {
      await checkOverlay(page, saved, true);
      await page.setViewportSize({ width: 360, height: 720 });
      await page.waitForFunction(() => innerWidth === 360 && document.querySelector("canvas").clientWidth < 600);
      await ready();
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      await checkOverlay(page, saved, true);
    }
  }
  return { screen, operation, frameSha256 };
}
