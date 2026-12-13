// Automated WCAG 2.2 Level AA contrast verification for the web reader across
// idle, error, EPUB, and PDF states using axe-core and computed border checks.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "../../target/web-test/node_modules/playwright-core/index.mjs";
import { serve } from "./serve.mjs";

const axeSource = readFileSync(
  new URL("../../target/web-test/node_modules/axe-core/axe.min.js", import.meta.url),
  "utf8",
);
const rootDir = new URL("../..", import.meta.url);
const python = process.platform === "win32" ? "python" : "python3";
const viewport = { width: 1120, height: 780 };
const screenshotsDir = process.env.HEBI_SCREENSHOTS;

function parseRgb(value) {
  const match = value.match(/rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/);
  assert.ok(match, `expected rgb() color, got: ${value}`);
  return match.slice(1, 4).map(Number);
}

function relativeLuminance([r, g, b]) {
  const channel = v => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}

function contrastRatio(rgbA, rgbB) {
  const l1 = relativeLuminance(rgbA);
  const l2 = relativeLuminance(rgbB);
  const lighter = Math.max(l1, l2);
  const darker = Math.min(l1, l2);
  return (lighter + 0.05) / (darker + 0.05);
}

function buildFixtures(dir) {
  const epubPath = join(dir, "mini.epub");
  const pdfPath = join(dir, "two-pages.pdf");
  execFileSync(
    python,
    [
      "-B",
      "-c",
      [
        "import sys",
        "from pathlib import Path",
        "sys.path.insert(0, 'scripts')",
        "sys.path.insert(0, 'tests/fixtures/m1')",
        "from controls import mini_epub, two_pages",
        "from verify_m0 import package",
        "tmp = Path(sys.argv[1])",
        "src = tmp / 'mini'",
        "mini_epub(src)",
        "package(src, tmp / 'mini.epub')",
        "(tmp / 'two-pages.pdf').write_bytes(two_pages())",
      ].join("\n"),
      dir,
    ],
    { cwd: rootDir },
  );
  return { epubPath, pdfPath };
}

async function capture(page, name) {
  if (!screenshotsDir) return;
  const png = await page.screenshot();
  writeFileSync(join(screenshotsDir, `contrast-${name}.png`), png);
}

async function runAxeContrast(page, stateName) {
  await page.evaluate(src => {
    if (!window.axe) (0, eval)(src);
  }, axeSource);
  const results = await page.evaluate(async () => {
    return window.axe.run(document, {
      runOnly: { type: "rule", values: ["color-contrast"] },
    });
  });
  assert.equal(
    results.violations.length,
    0,
    `axe color-contrast violations in ${stateName}: ${JSON.stringify(results.violations, null, 2)}`,
  );
  return results.passes.length;
}

async function checkBorderContrast(page, selector, expectedBg, minRatio = 3.0) {
  const styles = await page.evaluate(sel => {
    const el = document.querySelector(sel);
    const rootBg = getComputedStyle(document.documentElement).backgroundColor;
    const cs = getComputedStyle(el);
    return {
      rootBg,
      borderTopColor: cs.borderTopColor,
      borderTopWidth: cs.borderTopWidth,
      backgroundColor: cs.backgroundColor,
    };
  }, selector);
  assert.equal(styles.borderTopWidth, "1px", `${selector} should have a 1px border`);
  const borderRgb = parseRgb(styles.borderTopColor);
  const rootBgRgb = parseRgb(styles.rootBg);
  assert.deepEqual(rootBgRgb, expectedBg, `unexpected root background: ${styles.rootBg}`);
  const ratio = contrastRatio(borderRgb, rootBgRgb);
  assert.ok(
    ratio >= minRatio,
    `${selector} border contrast against #f3f2ed is ${ratio.toFixed(2)}:1 (expected >= ${minRatio}:1)`,
  );
  return ratio;
}

const workdir = mkdtempSync(join(tmpdir(), "hebi-contrast-"));
const { epubPath, pdfPath } = buildFixtures(workdir);
const browser = await chromium.launch({ channel: process.env.HEBI_BROWSER });
const service = await serve();
const ROOT_BG = [0xf3, 0xf2, 0xed];
const PAPER_BG = [0xff, 0xfe, 0xfa];

try {
  // bypassCSP allows injecting axe-core into the test page without relaxing index.html CSP.
  const context = await browser.newContext({ viewport, bypassCSP: true });
  context.setDefaultTimeout(10000);
  const page = await context.newPage();

  // 1. Idle state (welcome screen)
  await page.goto(service.url);
  await page.waitForSelector("body[data-state=idle]");
  const idlePasses = await runAxeContrast(page, "idle");
  const idleColors = await page.evaluate(() => ({
    local: getComputedStyle(document.querySelector("#local")).color,
    hint: getComputedStyle(document.querySelector("#hint")).color,
    privacy: getComputedStyle(document.querySelector("#privacy")).color,
  }));
  const localRatio = contrastRatio(parseRgb(idleColors.local), ROOT_BG);
  const hintRatio = contrastRatio(parseRgb(idleColors.hint), ROOT_BG);
  assert.ok(localRatio >= 4.5, `#local contrast ${localRatio.toFixed(2)}:1 < 4.5:1`);
  assert.ok(
    relativeLuminance(parseRgb(idleColors.local)) > relativeLuminance(parseRgb(idleColors.hint)),
    `--muted (${idleColors.local}) should stay lighter than #hint (${idleColors.hint})`,
  );
  await capture(page, "idle");

  // 2. Error state
  await page.setInputFiles("#file", {
    name: "bad.pdf",
    mimeType: "application/pdf",
    buffer: Buffer.from("%PDF-"),
  });
  await page.waitForSelector("body[data-state=error]");
  const errorPasses = await runAxeContrast(page, "error");
  await capture(page, "error");

  // 3. EPUB state
  await page.reload();
  await page.setInputFiles("#file", epubPath);
  await page.waitForSelector("body[data-state=ready][data-format=epub]");
  const epubPasses = await runAxeContrast(page, "epub");
  const epubStepperRatio = await checkBorderContrast(page, ".stepper", ROOT_BG, 3.0);
  const chapterHeaderColor = await page.evaluate(
    () => getComputedStyle(document.querySelector("article span")).color,
  );
  const chapterRatio = contrastRatio(parseRgb(chapterHeaderColor), PAPER_BG);
  assert.ok(chapterRatio >= 4.5, `article span contrast ${chapterRatio.toFixed(2)}:1 < 4.5:1`);
  await capture(page, "epub");

  // 4. PDF state
  await page.click("#close");
  await page.waitForSelector("body[data-state=idle]");
  await page.setInputFiles("#file", pdfPath);
  await page.waitForSelector("body[data-state=ready][data-format=pdf]");
  const pdfPasses = await runAxeContrast(page, "pdf");
  const pdfStepperRatio = await checkBorderContrast(page, ".stepper", ROOT_BG, 3.0);
  const pdfFindRatio = await checkBorderContrast(page, "#find", ROOT_BG, 3.0);
  const placeholderStyle = await page.evaluate(() => {
    const cs = getComputedStyle(document.querySelector("#find input"), "::placeholder");
    return { color: cs.color, opacity: cs.opacity };
  });
  assert.equal(placeholderStyle.opacity, "1", "#find input::placeholder opacity should be 1");
  const placeholderRatio = contrastRatio(parseRgb(placeholderStyle.color), PAPER_BG);
  assert.ok(
    placeholderRatio >= 4.5,
    `#find input::placeholder contrast ${placeholderRatio.toFixed(2)}:1 < 4.5:1`,
  );
  await capture(page, "pdf");

  console.log(
    JSON.stringify(
      {
        status: "pass",
        axePasses: { idle: idlePasses, error: errorPasses, epub: epubPasses, pdf: pdfPasses },
        ratios: {
          localOnRoot: Number(localRatio.toFixed(2)),
          hintOnRoot: Number(hintRatio.toFixed(2)),
          chapterHeaderOnPaper: Number(chapterRatio.toFixed(2)),
          epubStepperBorderOnRoot: Number(epubStepperRatio.toFixed(2)),
          pdfStepperBorderOnRoot: Number(pdfStepperRatio.toFixed(2)),
          pdfFindBorderOnRoot: Number(pdfFindRatio.toFixed(2)),
          pdfFindPlaceholderOnPaper: Number(placeholderRatio.toFixed(2)),
        },
      },
      null,
      2,
    ),
  );
} finally {
  await browser.close();
  service.server.close();
  rmSync(workdir, { recursive: true, force: true });
}
