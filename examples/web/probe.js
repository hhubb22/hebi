function check(condition, message) {
  if (!condition) throw Error(message);
}

// All probe requests are serialized. A missing reply fails the browser run.
function exchange(endpoint, data, transfers = []) {
  return new Promise((resolve, reject) => {
    endpoint.onmessage = event => {
      endpoint.onmessage = null;
      if (event.data.type === "failure") reject(Error(event.data.message));
      else resolve(event.data);
    };
    endpoint.onmessageerror = () => reject(Error("invalid message"));
    endpoint.onerror = event => reject(Error(event.message));
    endpoint.postMessage(data, transfers);
  });
}

const scope = { instance: 1, snapshot: 12, grant: 3, occurrence: 2, resource: "chapter" };
const chapter = {
  path: "/body/p[1]/text()[1]",
  text: "Opening 🐍 a document with some words before the target anchor.",
};
const start = chapter.text.indexOf("target");
const anchor = { path: chapter.path, start, end: start + 6, occurrence: 2, resource: "chapter" };

class Reader {
  frame = document.createElement("iframe");
  channel = new MessageChannel();
  layout = 0;

  async mount() {
    const { frame, channel } = this;
    frame.sandbox = "allow-scripts";
    frame.width = 760;
    frame.height = 240;
    frame.srcdoc = await (await fetch("/reader.html")).text();
    const loaded = new Promise(resolve => frame.onload = resolve);
    document.body.append(frame);
    await loaded;
    // The sandbox has an opaque origin. Transfer the private endpoint only
    // to the exact iframe we created. No window-level resource API exists.
    frame.contentWindow.postMessage(null, "*", [channel.port2]);
  }

  request(message) {
    return exchange(this.channel.port1, message);
  }

  accepts(port, candidate) {
    return port === this.channel.port1 && this.frame.isConnected &&
      Object.keys(scope).every(key => candidate?.[key] === scope[key]);
  }

  async open(candidate, resource) {
    const req = await this.request({ type: "open", scope: candidate, resource });
    if (req.type !== "read" || !this.accepts(this.channel.port1, req.scope) ||
        req.id !== scope.resource) return null;
    return this.request({ type: "content", ...chapter });
  }

  measure(width, source = anchor) {
    this.frame.width = width;
    return this.request({ type: "measure", width, layout: ++this.layout, anchor: source });
  }

  current(port, reply) {
    return reply.type === "geometry" && this.accepts(port, reply.scope) &&
      reply.layout === this.layout;
  }

  close() {
    this.channel.port1.close();
    this.frame.remove();
  }
}

async function verifyBridge() {
  const view = new Reader();
  await view.mount();
  const port = view.channel.port1;
  check(!await view.open(scope, "../other"), "foreign resource accepted");
  check(!await view.open({ ...scope, grant: 2 }, scope.resource), "old grant accepted");
  const mounted = await view.open(scope, scope.resource);
  check(mounted?.isolated && mounted.origin === "null", "sandbox isolation failed");
  check((await view.measure(760, { ...anchor, occurrence: 1 })).type === "invalid",
    "wrong spine occurrence");
  const wide = await view.measure(760);
  check(view.current(port, wide), "missing initial geometry");
  const narrow = await view.measure(160);
  check(view.current(port, narrow) && !view.current(port, wide), "stale layout accepted");
  for (const reply of [wide, narrow]) {
    check(reply.text === "target" && reply.rects.length === 1 &&
      reply.rects[0][2] > 0 && reply.rects[0][3] > 0, "invalid DOM range");
  }
  check(narrow.rects[0][1] > wide.rects[0][1], "anchor did not reflow");
  view.close();
  const next = new Reader();
  await next.mount();
  next.layout = narrow.layout;
  check(!next.current(port, narrow), "old frame accepted after replacement");
  next.close();
  return [wide.rects[0], narrow.rects[0]];
}

const DEFAULT_CANVAS_LABEL = "Rendered page canvas";

class Painter {
  canvas = document.createElement("canvas");
  context = this.canvas.getContext("2d");
  worker = new Worker("/worker.js");
  #layout = 1;
  held = new Set();
  rowText = new Map();

  constructor() {
    this.canvas.setAttribute("role", "img");
    this.#syncAccessibility();
  }

  get layout() {
    return this.#layout;
  }

  set layout(value) {
    if (value !== this.#layout) {
      this.#layout = value;
      this.rowText.clear();
      this.#syncAccessibility();
    }
  }

  #syncAccessibility() {
    const rows = Array.from(this.rowText.keys()).sort((a, b) => a - b);
    if (!rows.length) {
      this.canvas.setAttribute("aria-label", DEFAULT_CANVAS_LABEL);
      this.canvas.replaceChildren();
      return;
    }
    const lines = rows.map(row => this.rowText.get(row));
    this.canvas.setAttribute("aria-label", lines.join(" "));
    const nodes = [];
    for (let i = 0; i < lines.length; i++) {
      if (i > 0) nodes.push(document.createTextNode("\n"));
      nodes.push(document.createTextNode(lines[i]));
    }
    this.canvas.replaceChildren(...nodes);
  }

  async tile(row) {
    check(!this.held.size, "tile still on loan");
    const owner = this.worker;
    const reply = await exchange(owner, { type: "render", row, layout: this.layout });
    check(reply.type === "tile" && reply.row === row && reply.buffer.byteLength === 8192 &&
      typeof reply.text === "string", "bad tile");
    const lease = { owner, ...reply };
    this.held.add(lease);
    return lease;
  }

  async finish(lease) {
    if (!this.held.delete(lease)) return false;
    const { owner, layout, buffer, row, id, text } = lease;
    lease.buffer = null;
    // The original owner may have been terminated. Never return a buffer
    // to its replacement, even if both workers issued the same numeric ID.
    if (owner !== this.worker) return false;
    const fresh = layout === this.layout;
    if (fresh) {
      const image = new ImageData(new Uint8ClampedArray(buffer), 64, 32);
      this.context.putImageData(image, 0, row * 32);
      const normalized = typeof text === "string" ? text.trim() : "";
      if (normalized) this.rowText.set(row, normalized);
      else this.rowText.delete(row);
      this.#syncAccessibility();
    }
    const reply = await exchange(owner, { type: "return", id, buffer }, [buffer]);
    check(reply.type === "returned" && reply.id === id && !buffer.byteLength, "return failed");
    return fresh;
  }
}

async function verifyWorker() {
  const painter = new Painter();
  check(painter.canvas.getAttribute("role") === "img", "missing canvas role");
  check(painter.canvas.getAttribute("aria-label") === DEFAULT_CANVAS_LABEL,
    "missing default canvas aria-label");
  check(painter.canvas.textContent === "", "unexpected initial fallback text");
  const stale = await painter.tile(0);
  painter.layout++;
  check(!await painter.finish(stale), "stale paint");
  check(!painter.context.getImageData(8, 8, 1, 1).data[3], "stale pixels visible");
  check(painter.canvas.getAttribute("aria-label") === DEFAULT_CANVAS_LABEL &&
    painter.canvas.textContent === "", "stale text visible");
  const abandoned = await painter.tile(0);
  check(abandoned.reused, "discarded tile was not recycled");
  painter.worker.terminate();
  painter.worker = new Worker("/worker.js");
  check(!await painter.finish(abandoned) && !abandoned.buffer, "old worker accepted");
  check(painter.canvas.getAttribute("aria-label") === DEFAULT_CANVAS_LABEL &&
    painter.canvas.textContent === "", "terminated worker text visible");
  const committed = [];
  for (const row of [0, 1]) {
    const tile = await painter.tile(row);
    check(tile.reused === Boolean(row), "unexpected buffer reuse");
    if (row === 1) {
      const reply = await exchange(painter.worker, { type: "return", id: tile.id - 1 });
      check(reply.type === "ignored", "duplicate return affected active lease");
    }
    check(await painter.finish(tile), "lost tile");
    check(!await painter.finish(tile), "duplicate release");
    committed.push(tile.text);
    check(painter.canvas.getAttribute("aria-label") === committed.join(" "),
      "canvas aria-label out of sync");
    check(painter.canvas.textContent === committed.join("\n"),
      "canvas fallback text out of sync");
    check(Array.from(painter.canvas.childNodes).every(node => node.nodeType === Node.TEXT_NODE),
      "canvas fallback contains non-text nodes");
  }
  const ariaLabel = painter.canvas.getAttribute("aria-label");
  const pixels = painter.context.getImageData(0, 0, 64, 64).data;
  for (let i = 0; i < pixels.length; i += 4) {
    const x = (i / 4) % 64, y = Math.floor(i / 256);
    const expected = x >= 8 && x < 56 && y >= 8 && y < 56 ? [17, 85, 204, 255] : [0, 0, 0, 0];
    check(expected.every((v, k) => v === pixels[i + k]), "unexpected RGBA output");
  }
  painter.layout++;
  check(painter.canvas.getAttribute("aria-label") === DEFAULT_CANVAS_LABEL &&
    painter.canvas.textContent === "", "layout change did not reset canvas text");
  painter.worker.terminate();
  check(!painter.held.size, "leaked host lease");
  return { verifiedPixels: pixels.length / 4, held: painter.held.size, ariaLabel };
}

window.result = Promise.all([verifyBridge(), verifyWorker()]);
