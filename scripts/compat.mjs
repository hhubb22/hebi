// Exercise the real reader protocol. No DOM or storage is involved.
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { exchange } from "../examples/web/sidecar.js";

const module = await WebAssembly.compile(readFileSync(process.argv[2]));
const inputs = JSON.parse(readFileSync(0, "utf8"));
const layout = { width: 800, height: 600, dpr: 1, zoom: 1, rotation: 0 };

async function run(bytes, mode, checkToc, checkPdf) {
  let navigation;
  const api = (await WebAssembly.instantiate(module)).exports;
  const sha = createHash("sha256").update(bytes).digest("hex");
  for (const command of [
    { type: "open", name: "case", mode },
    { type: "start" },
    { type: "render", frame: 1, index: 0, layout },
  ]) {
    const { reply, image } = exchange(api, command, command.type === "open" ? bytes : undefined);
    const { diagnostics, error } = reply;
    if (error) return { stage: command.type, result: "rejected", error, diagnostics };
    if (command.type === "open" && reply.scope.identity.revision.Stable !== "sha256:" + sha) {
      throw Error("revision mismatch");
    }
    if (command.type === "open" && checkToc) {
      navigation = { pages: reply.meta.pages, toc: reply.meta.toc };
    }
    if (command.type === "render") {
      if (reply.unavailable) {
        const reason = diagnostics.entries.at(-1);
        if (reason?.outcome !== "rejected" || reason.cause !== reply.unavailable) throw Error("missing failure reason");
        return { stage: "render", result: "rejected", error: reason.code, diagnostics };
      }
      if (reply.xhtml) {
        return { stage: "render", result: "xhtml", assets: Object.keys(reply.assets).length, diagnostics, navigation };
      }
      if (reply.page && image?.length === reply.width * reply.height * 4 && image.some(x => x !== 255)) {
        const { declaredStartxref, startxref, physicalXref, revisionSources, recovery, writebackDenied } = reply;
        const pdf = checkPdf ? { sha256: sha, declaredStartxref, startxref, physicalXref,
          revisionSources, recovery, writebackDenied } : undefined;
        return { stage: "render", result: "pixels", page: reply.page, diagnostics, pdf };
      }
      throw Error("no chapter or nonblank pixel buffer");
    }
  }
}

for (const { id, data, mode, checkToc, checkPdf } of inputs) {
  try {
    const observation = await run(Buffer.from(data, "base64"), mode, checkToc, checkPdf);
    console.log(JSON.stringify({ id, mode, ...observation }));
  } catch (e) {
    console.log(JSON.stringify({ id, mode, failure: e.message }));
  }
}
