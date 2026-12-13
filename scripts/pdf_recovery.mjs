// Use the same in-memory bytes as Hebi, with a separate loading task for each PDF.
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const { build, getDocument, version } = await import(pathToFileURL(process.argv[2]));
const results = {};
const inputs = JSON.parse(readFileSync(0, "utf8"));
for (const [name, data] of Object.entries(inputs)) {
  const warnings = [];
  const log = console.log;
  console.log = (...args) => warnings.push(args.join(" "));
  const task = getDocument({ data: new Uint8Array(Buffer.from(data, "base64")), isEvalSupported: false });
  try {
    const doc = await task.promise;
    const page = await doc.getPage(1);
    results[name] = { pdfjs: { width: page.getViewport({ scale: 1 }).width, warnings } };
  } catch (error) {
    results[name] = { pdfjs: { error: error.message, warnings } };
  } finally {
    await task.destroy();
    console.log = log;
  }
}
console.log(JSON.stringify({ pdfjs: { version, build }, results }));
