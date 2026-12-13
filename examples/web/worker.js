// One outstanding lease bounds the pixel queue. A returned buffer is reused
// for the next tile, but its old ID can never return a subsequent lease.
const wasm = WebAssembly.instantiateStreaming(fetch("/cpu.wasm"))
  .then(({ instance }) => instance.exports);
let active = null;
let recycled;
let sequence = 0;

self.onmessage = async ({ data }) => {
  try {
    if (data.type === "return") {
      if (!active || data.id !== active.id || data.buffer?.byteLength !== active.bytes) {
        postMessage({ type: "ignored" });
        return;
      }
      recycled = data.buffer;
      active = null;
      postMessage({ type: "returned", id: data.id });
      return;
    }
    if (data.type !== "render" || active) throw Error("invalid dispatch");
    const id = ++sequence;
    active = { id };
    const api = await wasm;
    const start = api.hebi_render(data.row);
    if (!start) throw Error("tile rejected");
    const reused = !!recycled;
    let buffer;
    try {
      active.bytes = api.hebi_bytes();
      buffer = recycled ?? new ArrayBuffer(active.bytes);
      recycled = undefined;
      new Uint8Array(buffer).set(new Uint8Array(api.memory.buffer, start, active.bytes));
    } finally {
      if (!api.hebi_release() || api.hebi_release() || api.hebi_bytes()) {
        throw Error("WASM lease not released exactly once");
      }
    }
    const text = `Tile row ${data.row} (layout ${data.layout})`;
    postMessage({ type: "tile", id, reused, row: data.row, layout: data.layout, text, buffer }, [buffer]);
    if (buffer.byteLength !== 0) throw Error("worker still owns pixels");
  } catch (error) {
    postMessage({ type: "failure", message: String(error) });
  }
};
