// Playwright regression tests for native <dialog> Web reader overlays (#toc and #detail).
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "./serve.mjs";

const VIEWPORTS = [
  { width: 1280, height: 800, name: "desktop-1280x800" },
  { width: 768, height: 800, name: "tablet-768x800" },
  { width: 320, height: 568, name: "mobile-320x568" },
];

// Build a self-contained 5-page PDF where page 2 includes two XYZ outline entries
// and a Highlight annotation with /Contents so both #outline and .region are rendered.
function buildSamplePdf() {
  const pageCount = 5;
  // Object numbers:
  // 1: Catalog, 2: Pages, 3..7: Page objects, 8..12: Content streams,
  // 13: Font, 14: Highlight annotation on page 2, 15: Annotation appearance XObject,
  // 16: Outlines root, 17: Outline item 1 (page 2), 18: Outline item 2 (page 2).
  const pageIds = Array.from({ length: pageCount }, (_, i) => 3 + i);
  const streamIds = Array.from({ length: pageCount }, (_, i) => 3 + pageCount + i);
  const fontId = 3 + pageCount * 2;
  const annotId = fontId + 1;
  const apId = annotId + 1;
  const outlinesId = apId + 1;
  const outline1Id = outlinesId + 1;
  const outline2Id = outline1Id + 1;

  const objects = [
    `<< /Type /Catalog /Pages 2 0 R /Outlines ${outlinesId} 0 R >>`,
    `<< /Type /Pages /Count ${pageCount} /Kids [${pageIds.map(id => `${id} 0 R`).join(" ")}] >>`,
  ];

  for (let i = 0; i < pageCount; i++) {
    const annots = i === 1 ? ` /Annots [${annotId} 0 R]` : "";
    objects.push(
      `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 360 480] /Resources << /Font << /F1 ${fontId} 0 R >> >> /Contents ${streamIds[i]} 0 R${annots} >>`,
    );
  }

  for (let i = 0; i < pageCount; i++) {
    const body = [
      "0.2 0.25 0.22 rg",
      `BT /F1 18 Tf 36 420 Td (Sample PDF Document - Page ${i + 1}) Tj ET`,
      "BT /F1 12 Tf 36 380 Td (Section overview text for keyboard overlay testing.) Tj ET",
      i === 1 ? "BT /F1 12 Tf 44 310 Td (Annotated passage on page 2) Tj ET" : "",
      "BT /F1 12 Tf 36 220 Td (Additional body lines for reading context.) Tj ET",
    ].filter(Boolean).join("\n") + "\n";
    objects.push(`<< /Length ${Buffer.byteLength(body, "ascii")} >>\nstream\n${body}endstream`);
  }

  objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
  objects.push(
    `<< /Type /Annot /Subtype /Highlight /Rect [36 300 276 328] /QuadPoints [36 328 276 328 36 300 276 300] /AP << /N ${apId} 0 R >> /Contents (Important note for page 2 annotation) >>`,
  );
  const apBody = "0.95 0.88 0.55 rg 0 0 240 28 re f\n";
  objects.push(
    `<< /Type /XObject /Subtype /Form /BBox [0 0 240 28] /Length ${Buffer.byteLength(apBody, "ascii")} >>\nstream\n${apBody}endstream`,
  );
  objects.push(`<< /Type /Outlines /First ${outline1Id} 0 R /Last ${outline2Id} 0 R /Count 2 >>`);
  objects.push(
    `<< /Title (Section 2.1 Overview) /Parent ${outlinesId} 0 R /Next ${outline2Id} 0 R /Dest [${pageIds[1]} 0 R /XYZ 36 380 0] >>`,
  );
  objects.push(
    `<< /Title (Section 2.2 Details) /Parent ${outlinesId} 0 R /Prev ${outline1Id} 0 R /Dest [${pageIds[1]} 0 R /XYZ 36 220 0] >>`,
  );

  let pdf = "%PDF-1.4\n% Hebi overlay dialog test\n";
  const offsets = [];
  for (let i = 0; i < objects.length; i++) {
    offsets.push(Buffer.byteLength(pdf, "ascii"));
    pdf += `${i + 1} 0 obj\n${objects[i]}\nendobj\n`;
  }
  const xrefOffset = Buffer.byteLength(pdf, "ascii");
  let xref = `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const offset of offsets) xref += `${String(offset).padStart(10, "0")} 00000 n \n`;
  pdf += `${xref}trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefOffset}\n%%EOF\n`;
  return Buffer.from(pdf, "ascii");
}

function observeRenders() {
  window.__renders = 0;
  const OriginalWorker = window.Worker;
  window.Worker = class extends OriginalWorker {
    postMessage(message, ...args) {
      if (message?.command?.type === "render") window.__renders++;
      super.postMessage(message, ...args);
    }
  };
}

async function waitReady(page) {
  await page.waitForFunction(() => ["ready", "error"].includes(document.body.dataset.state));
  assert.equal(await page.getAttribute("body", "data-state"), "ready");
}

async function maybeCapture(page, filename) {
  const dir = process.env.HEBI_SCREENSHOTS;
  if (!dir) return;
  const png = await page.screenshot();
  writeFileSync(join(dir, filename), png);
}

async function verifyViewport(browser, url, pdfBuffer, viewport) {
  const context = await browser.newContext({ viewport: { width: viewport.width, height: viewport.height } });
  context.setDefaultTimeout(10000);
  const errors = [];
  context.on("weberror", e => errors.push(e.error().message));
  await context.addInitScript(observeRenders);
  const page = await context.newPage();
  await page.goto(url);
  await page.setInputFiles("#file", { name: "Sample PDF Document.pdf", mimeType: "application/pdf", buffer: pdfBuffer });
  await waitReady(page);

  // Move to page 2 so current page is 2/5 with outline entries and an annotation region.
  await page.click("#next");
  await waitReady(page);
  assert.equal(await page.evaluate(() => document.getElementById("position").value), "2 / 5");

  const stageBefore = await page.evaluate(() => {
    const s = document.getElementById("stage");
    return { w: s.clientWidth, h: s.clientHeight, renders: window.__renders };
  });

  // 1. Open #toc from #contents via keyboard and verify immediate focus entry (0 Tabs).
  await page.focus("#contents");
  await page.keyboard.press("Enter");

  const tocOpenState = await page.evaluate(() => {
    const toc = document.getElementById("toc");
    const contents = document.getElementById("contents");
    const title = document.getElementById("toc-title");
    const close = document.getElementById("toc-close");
    const nav = toc.querySelector("nav");
    const active = document.activeElement;
    const stage = document.getElementById("stage");
    const buttons = Array.from(toc.querySelectorAll("button"));
    return {
      tag: toc.tagName,
      open: toc.open,
      labelledBy: toc.getAttribute("aria-labelledby"),
      titleText: title?.textContent?.trim(),
      closeLabel: close?.getAttribute("aria-label"),
      navLabel: nav?.getAttribute("aria-label"),
      expanded: contents.getAttribute("aria-expanded"),
      activeText: active?.textContent?.trim(),
      activeCurrent: active?.getAttribute("aria-current"),
      activeInsideToc: toc.contains(active),
      stageW: stage.clientWidth,
      stageH: stage.clientHeight,
      renders: window.__renders,
      buttonTops: buttons.map(b => b.getBoundingClientRect().top),
    };
  });

  assert.equal(tocOpenState.tag, "DIALOG");
  assert.equal(tocOpenState.open, true);
  assert.equal(tocOpenState.labelledBy, "toc-title");
  assert.equal(tocOpenState.titleText, "目录");
  assert.equal(tocOpenState.closeLabel, "关闭目录");
  assert.equal(tocOpenState.navLabel, "目录");
  assert.equal(tocOpenState.expanded, "true");
  assert.equal(tocOpenState.activeInsideToc, true);
  assert.equal(tocOpenState.activeCurrent, "true");
  assert.equal(tocOpenState.activeText, "第 2 页");
  assert.equal(tocOpenState.stageW, stageBefore.w);
  assert.equal(tocOpenState.stageH, stageBefore.h);
  assert.equal(tocOpenState.renders, stageBefore.renders);
  // Visual top-to-bottom order matches DOM order.
  for (let i = 1; i < tocOpenState.buttonTops.length; i++) {
    assert.ok(tocOpenState.buttonTops[i] >= tocOpenState.buttonTops[i - 1], "TOC DOM order must match visual order");
  }

  await maybeCapture(page, `toc-${viewport.name}.png`);

  // 2. Verify Tab and Shift+Tab stay strictly inside #toc (zero background/obscured focus).
  const tocFocusableCount = tocOpenState.buttonTops.length;
  for (let i = 0; i < tocFocusableCount + 3; i++) {
    await page.keyboard.press("Tab");
    const inside = await page.evaluate(() => document.getElementById("toc").contains(document.activeElement));
    assert.equal(inside, true, `Tab ${i + 1} escaped #toc at ${viewport.name}`);
  }
  for (let i = 0; i < tocFocusableCount + 3; i++) {
    await page.keyboard.press("Shift+Tab");
    const inside = await page.evaluate(() => document.getElementById("toc").contains(document.activeElement));
    assert.equal(inside, true, `Shift+Tab ${i + 1} escaped #toc at ${viewport.name}`);
  }

  // 3. Verify ArrowLeft / ArrowRight do not turn pages while #toc is open.
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowLeft");
  assert.equal(await page.evaluate(() => document.getElementById("position").value), "2 / 5");
  assert.equal(await page.evaluate(() => window.__renders), stageBefore.renders);

  // 4. Dismiss #toc with Escape -> restores focus to #contents and aria-expanded="false".
  await page.keyboard.press("Escape");
  assert.deepEqual(await page.evaluate(() => ({
    open: document.getElementById("toc").open,
    expanded: document.getElementById("contents").getAttribute("aria-expanded"),
    activeId: document.activeElement?.id,
  })), { open: false, expanded: "false", activeId: "contents" });

  // 5. Re-open #toc and dismiss via close button -> restores focus to #contents.
  await page.keyboard.press("Enter");
  assert.equal(await page.evaluate(() => document.getElementById("toc").open), true);
  await page.click("#toc-close");
  assert.deepEqual(await page.evaluate(() => ({
    open: document.getElementById("toc").open,
    expanded: document.getElementById("contents").getAttribute("aria-expanded"),
    activeId: document.activeElement?.id,
  })), { open: false, expanded: "false", activeId: "contents" });

  // 6. Re-open #toc and dismiss via backdrop click -> restores focus to #contents.
  await page.keyboard.press("Enter");
  assert.equal(await page.evaluate(() => document.getElementById("toc").open), true);
  await page.mouse.click(viewport.width - 10, Math.floor(viewport.height / 2));
  assert.deepEqual(await page.evaluate(() => ({
    open: document.getElementById("toc").open,
    expanded: document.getElementById("contents").getAttribute("aria-expanded"),
    activeId: document.activeElement?.id,
  })), { open: false, expanded: "false", activeId: "contents" });

  // 7. Open #detail from the PDF .region button via keyboard.
  const region = page.locator("#page .region").first();
  await region.focus();
  await page.keyboard.press("Enter");

  const detailOpenState = await page.evaluate(() => {
    const detail = document.getElementById("detail");
    const title = document.getElementById("detail-title");
    const close = document.getElementById("detail-close");
    const paragraphs = Array.from(detail.querySelectorAll("p")).map(p => p.textContent);
    const stage = document.getElementById("stage");
    return {
      tag: detail.tagName,
      open: detail.open,
      roleAttr: detail.getAttribute("role"),
      labelledBy: detail.getAttribute("aria-labelledby"),
      titleText: title?.textContent?.trim(),
      closeLabel: close?.getAttribute("aria-label"),
      activeId: document.activeElement?.id,
      paragraphs,
      stageW: stage.clientWidth,
      stageH: stage.clientHeight,
      renders: window.__renders,
    };
  });

  assert.equal(detailOpenState.tag, "DIALOG");
  assert.equal(detailOpenState.open, true);
  assert.equal(detailOpenState.roleAttr, null);
  assert.equal(detailOpenState.labelledBy, "detail-title");
  assert.equal(detailOpenState.titleText, "原文批注");
  assert.equal(detailOpenState.closeLabel, "关闭详情");
  assert.equal(detailOpenState.activeId, "detail-close");
  assert.deepEqual(detailOpenState.paragraphs, ["Important note for page 2 annotation"]);
  assert.equal(detailOpenState.stageW, stageBefore.w);
  assert.equal(detailOpenState.stageH, stageBefore.h);
  assert.equal(detailOpenState.renders, stageBefore.renders);

  await maybeCapture(page, `detail-${viewport.name}.png`);

  // 8. Verify Tab / Shift+Tab stay inside #detail and Arrow keys are ignored.
  for (const key of ["Tab", "Tab", "Shift+Tab", "Shift+Tab"]) {
    await page.keyboard.press(key);
    const inside = await page.evaluate(() => document.getElementById("detail").contains(document.activeElement));
    assert.equal(inside, true, `${key} escaped #detail at ${viewport.name}`);
  }
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowLeft");
  assert.equal(await page.evaluate(() => document.getElementById("position").value), "2 / 5");
  assert.equal(await page.evaluate(() => window.__renders), stageBefore.renders);

  // 9. Dismiss #detail via Escape -> restores focus to triggering .region button.
  await page.keyboard.press("Escape");
  assert.deepEqual(await page.evaluate(() => ({
    open: document.getElementById("detail").open,
    hasParagraph: Boolean(document.querySelector("#detail p")),
    activeClass: document.activeElement?.className,
  })), { open: false, hasParagraph: false, activeClass: "region" });

  // 10. Dismiss #detail via close button -> restores focus to triggering .region button.
  await page.keyboard.press("Enter");
  assert.equal(await page.evaluate(() => document.getElementById("detail").open), true);
  await page.click("#detail-close");
  assert.deepEqual(await page.evaluate(() => ({
    open: document.getElementById("detail").open,
    activeClass: document.activeElement?.className,
  })), { open: false, activeClass: "region" });

  // 11. Dismiss #detail via backdrop click -> restores focus to triggering .region button.
  await page.keyboard.press("Enter");
  assert.equal(await page.evaluate(() => document.getElementById("detail").open), true);
  await page.mouse.click(8, 8);
  assert.deepEqual(await page.evaluate(() => ({
    open: document.getElementById("detail").open,
    activeClass: document.activeElement?.className,
  })), { open: false, activeClass: "region" });

  // 12. Detached trigger fallback: removing .region before Escape falls back cleanly to #contents or #stage.
  await page.keyboard.press("Enter");
  assert.equal(await page.evaluate(() => document.getElementById("detail").open), true);
  await page.evaluate(() => {
    document.querySelector("#page .region")?.remove();
  });
  const closed = page.evaluate(() => new Promise(resolve => {
    const detail = document.getElementById("detail");
    const onClose = () => {
      if (!detail.open) {
        detail.removeEventListener("close", onClose);
        resolve();
      }
    };
    detail.addEventListener("close", onClose);
  }));
  await page.keyboard.press("Escape");
  await closed;
  const fallbackFocus = await page.evaluate(() => ({
    open: document.getElementById("detail").open,
    activeTag: document.activeElement?.tagName,
    activeId: document.activeElement?.id,
  }));
  assert.equal(fallbackFocus.open, false);
  assert.notEqual(fallbackFocus.activeTag, "BODY");
  assert.ok(["contents", "stage"].includes(fallbackFocus.activeId), `Unexpected fallback focus: ${fallbackFocus.activeId}`);

  assert.deepEqual(errors, []);
  await context.close();
  console.log(`overlay-dialogs ${viewport.name}: pass`);
}

const pdfBuffer = buildSamplePdf();
const launchOptions = process.env.HEBI_BROWSER ? { channel: process.env.HEBI_BROWSER } : {};
const browser = await chromium.launch(launchOptions);
const service = await serve();
try {
  for (const viewport of VIEWPORTS) {
    await verifyViewport(browser, service.url, pdfBuffer, viewport);
  }
} finally {
  await browser.close();
  service.server.close();
}
