import { exchange, openSidecars, transact } from "./sidecar.js";

let api, scope, db;
function call(command, bytes) {
  const result = exchange(api, command, bytes);
  if (result.reply.error) throw Object.assign(Error(result.reply.error), { diagnostics: result.reply.diagnostics });
  return result;
}
function write(command) {
  return transact(db, scope, () => true, image => call(command, image));
}

async function run({ id, command }) {
  let result, pixels;
  switch (command.type) {
    case "openProtected":
    case "open": {
      const { file } = command;
      if (file.size > 32 << 20) throw Error("file size");
      const [{ instance }, bytes] = await Promise.all([
        WebAssembly.instantiateStreaming(fetch("/reader.wasm")), file.arrayBuffer(),
      ]);
      api = instance.exports;
      const { reply } = call({ type: command.type, name: file.name, mode: command.mode }, new Uint8Array(bytes));
      if (command.type === "openProtected") {
        result = reply;
        break;
      }
      scope = reply.scope;
      db = await openSidecars("hebi-local");
      result = { ...reply.meta, diagnostics: reply.diagnostics, ...await write({ type: "start" }) };
      break;
    }
    case "unlock":
      try {
        result = call({ type: "unlock", owner: command.owner }, command.input).reply;
      } finally {
        command.input.fill(0);
      }
      break;
    case "confirm":
      result = await write(command);
      break;
    case "highlight":
      result = await write({ ...command, nonce: crypto.randomUUID() });
      if (!result.existing) result = call({ type: "acknowledge" }).reply;
      break;
    case "close":
      result = call(command).reply;
      db?.close();
      break;
    default:
      ({ reply: result, image: pixels } = call(command));
  }
  // The copy out of WASM has exactly one owner. No pixel buffer is shared
  // with the journal and no lease survives a terminated worker.
  postMessage({ id, result, pixels }, pixels ? [pixels.buffer] : []);
}

let queue = Promise.resolve();
self.onmessage = ({ data }) => {
  queue = queue.then(() => run(data)).catch(error => postMessage({
    id: data.id, error: String(error), diagnostics: error.diagnostics,
  }));
};
