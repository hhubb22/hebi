// Playwright accessibility checks for examples/web/ covering semantic headings,
// live-region error announcements, format-aware labels, and decorative icons.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "./serve.mjs";

const python = process.platform === "win32" ? "python" : "python3";

function buildMiniEpub() {
  return execFileSync(
    python,
    [
      "-B",
      "-c",
      [
        "import io, pathlib, sys, tempfile, zipfile",
        "sys.path.insert(0, 'tests/fixtures/m1')",
        "import controls",
        "with tempfile.TemporaryDirectory() as tmp:",
        "    root = pathlib.Path(tmp)",
        "    controls.mini_epub(root)",
        "    buf = io.BytesIO()",
        "    with zipfile.ZipFile(buf, 'w') as zf:",
        "        zf.writestr('mimetype', (root / 'mimetype').read_bytes(), compress_type=zipfile.ZIP_STORED)",
        "        for p in sorted(root.rglob('*')):",
        "            if p.is_file() and p.name != 'mimetype':",
        "                zf.writestr(p.relative_to(root).as_posix(), p.read_bytes())",
        "    sys.stdout.buffer.write(buf.getvalue())",
      ].join("\n"),
    ],
    { cwd: new URL("../../", import.meta.url) },
  );
}

function buildPdf(objects, extraTrailer = "") {
  let pdf = "%PDF-1.4\n% Hebi accessibility fixture\n";
  const size = objects.length + 1;
  let xref = `xref\n0 ${size}\n0000000000 65535 f \n`;
  for (let i = 0; i < objects.length; i++) {
    xref += `${String(pdf.length).padStart(10, "0")} 00000 n \n`;
    pdf += `${i + 1} 0 obj\n${objects[i]}\nendobj\n`;
  }
  return Buffer.from(
    `${pdf}${xref}trailer\n<< /Size ${size} /Root 1 0 R ${extraTrailer}>>\nstartxref\n${pdf.length}\n%%EOF\n`,
    "ascii",
  );
}

function buildOverPageLimitPdf() {
  const count = 4097;
  const kids = Array.from({ length: count }, (_, i) => `${i + 3} 0 R`).join(" ");
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    `<< /Type /Pages /Count ${count} /Kids [${kids}] >>`,
  ];
  for (let i = 0; i < count; i++) {
    objects.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>");
  }
  return buildPdf(objects);
}

function buildAccessiblePdf() {
  const stream = "BT /F1 20 Tf 32 160 Td (Accessible page) Tj ET\n";
  const ap = "1 0.92 0.4 rg 0 0 150 27 re f\n";
  return buildPdf(
    [
      "<< /Type /Catalog /Pages 2 0 R /Outlines 6 0 R >>",
      "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
      "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 320 240] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R /Annots [8 0 R] >>",
      `<< /Length ${stream.length} >>\nstream\n${stream}endstream`,
      "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
      "<< /Type /Outlines /First 7 0 R /Last 7 0 R /Count 1 >>",
      "<< /Title (Section One) /Parent 6 0 R /Dest [ 3 0 R /XYZ 32 180 0 ] >>",
      "<< /Type /Annot /Subtype /Highlight /Rect [30 155 180 182] /QuadPoints [30 182 180 182 30 155 180 155] /Contents (Important margin note) /AP << /N 10 0 R >> >>",
      "<< /Title (Accessible Sample) >>",
      `<< /Type /XObject /Subtype /Form /BBox [0 0 150 27] /Length ${ap.length} >>\nstream\n${ap}endstream`,
    ],
    "/Info 9 0 R ",
  );
}

async function capture(page, name) {
  const dir = process.env.HEBI_SCREENSHOTS;
  if (dir) writeFileSync(join(dir, `a11y-${name}.png`), await page.screenshot());
}

async function visibleHeadings(page) {
  return page.evaluate(() => {
    const isVisible = el => {
      const style = getComputedStyle(el);
      if (style.display === "none" || style.visibility === "hidden") return false;
      const rect = el.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    };
    return [...document.querySelectorAll("h1, h2, h3, h4, h5, h6")]
      .filter(isVisible)
      .map(el => ({ tag: el.tagName, id: el.id || null, text: el.textContent.trim() }));
  });
}

async function assertButtonSvgsHidden(page) {
  const svgs = await page.evaluate(() =>
    [...document.querySelectorAll("button svg")].map(svg => ({
      button: svg.closest("button").id || svg.closest("button").getAttribute("aria-label"),
      ariaHidden: svg.getAttribute("aria-hidden"),
    })),
  );
  assert.equal(svgs.length, 8);
  for (const icon of svgs) {
    assert.equal(icon.ariaHidden, "true", `button icon ${icon.button} missing aria-hidden="true"`);
  }
}

async function assertWelcomeStatus(page, expectedHeadline, expectedHint) {
  const status = await page.evaluate(() => {
    const box = document.getElementById("welcome-status");
    const headline = document.getElementById("headline");
    const hint = document.getElementById("hint");
    return {
      role: box?.getAttribute("role"),
      live: box?.getAttribute("aria-live"),
      atomic: box?.getAttribute("aria-atomic"),
      containsHeadline: box?.contains(headline) ?? false,
      containsHint: box?.contains(hint) ?? false,
      headlineLive: headline?.getAttribute("aria-live"),
      headline: headline?.textContent,
      hint: hint?.textContent,
    };
  });
  assert.deepEqual(status, {
    role: "status",
    live: "polite",
    atomic: "true",
    containsHeadline: true,
    containsHint: true,
    headlineLive: null,
    headline: expectedHeadline,
    hint: expectedHint,
  });
}

const browser = await chromium.launch({ channel: process.env.HEBI_BROWSER });
const service = await serve();
try {
  const context = await browser.newContext({ viewport: { width: 1120, height: 780 } });
  context.setDefaultTimeout(10000);
  const errors = [];
  context.on("weberror", e => errors.push(e.error().message));
  const page = await context.newPage();
  await page.goto(service.url);

  // 1. Idle state: heading hierarchy, live region, header alignment, outputs, button SVGs.
  assert.deepEqual(await visibleHeadings(page), [
    { tag: "H1", id: "headline", text: "打开一本书" },
  ]);
  assert.ok(await page.isHidden("#title"));
  await assertWelcomeStatus(page, "打开一本书", "将 EPUB 或 PDF 拖到这里，或从设备中选择。");
  assert.equal(await page.getAttribute("#size", "aria-label"), "当前字号");
  assert.equal(await page.getAttribute("#position", "aria-label"), "阅读进度");
  await assertButtonSvgsHidden(page);
  const headerLayout = await page.evaluate(() => {
    const header = document.querySelector("header").getBoundingClientRect();
    const brand = document.querySelector(".brand").getBoundingClientRect();
    const privacy = document.getElementById("privacy").getBoundingClientRect();
    return {
      brandLeft: brand.left - header.left,
      privacyRightGap: header.right - privacy.right,
      privacyRightOfCenter: privacy.left > header.left + header.width / 2,
    };
  });
  assert.ok(headerLayout.privacyRightOfCenter, "expected #privacy right-aligned in idle header");
  assert.ok(headerLayout.privacyRightGap < 80, `unexpected #privacy right gap: ${headerLayout.privacyRightGap}`);
  await capture(page, "idle");

  // 2a. Generic error path inside #welcome-status.
  await page.setInputFiles("#file", {
    name: "corrupt.pdf",
    mimeType: "application/pdf",
    buffer: Buffer.from("%PDF-"),
  });
  await page.waitForSelector("body[data-state=error]");
  assert.deepEqual(await visibleHeadings(page), [
    { tag: "H1", id: "headline", text: "无法打开文档" },
  ]);
  await assertWelcomeStatus(
    page,
    "无法打开文档",
    "请检查文件是否完整，或选择其他未加密的 EPUB 或 PDF。",
  );
  await capture(page, "error-generic");

  // 2b. 32 MiB file-size error path inside #welcome-status.
  await page.evaluate(() => {
    const dt = new DataTransfer();
    dt.items.add(new File([new Uint8Array((32 << 20) + 1)], "oversize.pdf", { type: "application/pdf" }));
    window.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, cancelable: true }));
  });
  await page.waitForFunction(
    () =>
      document.body.dataset.state === "error" &&
      document.getElementById("hint").textContent === "请选择不超过 32 MiB 的文件。",
  );
  await assertWelcomeStatus(page, "无法打开文档", "请选择不超过 32 MiB 的文件。");

  // 2c. 1-4096 page-count error path inside #welcome-status.
  await page.setInputFiles("#file", {
    name: "too-many-pages.pdf",
    mimeType: "application/pdf",
    buffer: buildOverPageLimitPdf(),
  });
  await page.waitForFunction(
    () =>
      document.body.dataset.state === "error" &&
      document.getElementById("hint").textContent === "请选择包含 1 至 4096 个章节或页面的文档。",
  );
  await assertWelcomeStatus(
    page,
    "无法打开文档",
    "请选择包含 1 至 4096 个章节或页面的文档。",
  );

  // 3. EPUB reading mode: visible h1 + h2, format-specific labels, hidden button SVGs.
  await page.setInputFiles("#file", {
    name: "mini.epub",
    mimeType: "application/epub+zip",
    buffer: buildMiniEpub(),
  });
  await page.waitForSelector("body[data-state=ready][data-format=epub]");
  assert.ok(await page.isHidden("#welcome"));
  assert.deepEqual(await visibleHeadings(page), [
    { tag: "H1", id: "title", text: "mini.epub" },
    { tag: "H2", id: null, text: "Moon" },
  ]);
  assert.equal(await page.getAttribute("#less", "aria-label"), "减小字号");
  assert.equal(await page.getAttribute("#more", "aria-label"), "增大字号");
  assert.equal(await page.getAttribute("#size", "aria-label"), "当前字号");
  assert.equal(await page.getAttribute("#position", "aria-label"), "阅读进度");
  await assertButtonSvgsHidden(page);
  await capture(page, "epub");

  await page.click("#close");
  await page.waitForSelector("body[data-state=idle]");
  assert.deepEqual(await visibleHeadings(page), [
    { tag: "H1", id: "headline", text: "打开一本书" },
  ]);

  // 4. PDF reading mode: visible h1, format-specific labels, #outline h2, #detail h2.
  await page.setInputFiles("#file", {
    name: "accessible.pdf",
    mimeType: "application/pdf",
    buffer: buildAccessiblePdf(),
  });
  await page.waitForSelector("body[data-state=ready][data-format=pdf]");
  assert.ok(await page.isHidden("#welcome"));
  assert.deepEqual(await visibleHeadings(page), [
    { tag: "H1", id: "title", text: "Accessible Sample" },
  ]);
  assert.equal(await page.getAttribute("#less", "aria-label"), "缩小页面");
  assert.equal(await page.getAttribute("#more", "aria-label"), "放大页面");
  assert.equal(await page.getAttribute("#size", "aria-label"), "缩放比例");
  assert.equal(await page.getAttribute("#position", "aria-label"), "阅读进度");
  await assertButtonSvgsHidden(page);

  await page.click("#contents");
  await page.waitForSelector("#outline");
  assert.equal(await page.getAttribute("#outline", "aria-labelledby"), "outline-heading");
  assert.deepEqual(await visibleHeadings(page), [
    { tag: "H1", id: "title", text: "Accessible Sample" },
    { tag: "H2", id: "outline-heading", text: "本页目录" },
  ]);
  await capture(page, "pdf-outline");

  await page.click("#contents");
  await page.click("#page .region");
  await page.waitForSelector("#detail");
  assert.equal(await page.getAttribute("#detail", "role"), "status");
  assert.equal(await page.getAttribute("#detail", "aria-labelledby"), "detail-title");
  assert.equal(await page.textContent("#detail p"), "Important margin note");
  assert.deepEqual(await visibleHeadings(page), [
    { tag: "H1", id: "title", text: "Accessible Sample" },
    { tag: "H2", id: "detail-title", text: "原文批注" },
  ]);
  await capture(page, "pdf-detail");

  await page.click("#close");
  await page.waitForSelector("body[data-state=idle]");
  assert.deepEqual(errors, []);
  console.log("accessibility: pass");
} finally {
  await browser.close();
  service.server.close();
}
