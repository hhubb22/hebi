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
const openingText = "Opening 🐍 a document with some words before the target anchor.";
const quoteText = "A quoted passage with a secondary anchor for multi-block reflow.";
const chapter = {
  title: "Sample Chapter",
  titlePath: "/body/h1[1]/text()[1]",
  blocks: [
    {
      tag: "p",
      children: [{ text: openingText, path: "/body/p[1]/text()[1]" }],
    },
    {
      tag: "section",
      children: [
        { tag: "h2", children: [{ text: "Semantic Blocks", path: "/body/section[1]/h2[1]/text()[1]" }] },
        {
          tag: "p",
          children: [
            { text: "Contains ", path: "/body/section[1]/p[1]/text()[1]" },
            { tag: "em", children: [{ text: "emphasized", path: "/body/section[1]/p[1]/em[1]/text()[1]" }] },
            { text: ", ", path: "/body/section[1]/p[1]/text()[2]" },
            { tag: "strong", children: [{ text: "strong", path: "/body/section[1]/p[1]/strong[1]/text()[1]" }] },
            { text: ", and ", path: "/body/section[1]/p[1]/text()[3]" },
            { tag: "code", children: [{ text: "inline code", path: "/body/section[1]/p[1]/code[1]/text()[1]" }] },
            { text: ".", path: "/body/section[1]/p[1]/text()[4]" },
          ],
        },
        {
          tag: "blockquote",
          children: [
            { tag: "p", children: [{ text: quoteText, path: "/body/section[1]/blockquote[1]/p[1]/text()[1]" }] },
          ],
        },
        {
          tag: "ul",
          children: [
            { tag: "li", children: [{ text: "First list item", path: "/body/section[1]/ul[1]/li[1]/text()[1]" }] },
            { tag: "li", children: [{ text: "Second list item", path: "/body/section[1]/ul[1]/li[2]/text()[1]" }] },
          ],
        },
      ],
    },
  ],
};
const start = openingText.indexOf("target");
const anchor = { path: "/body/p[1]/text()[1]", start, end: start + 6, occurrence: 2, resource: "chapter" };
const quoteStart = quoteText.indexOf("anchor");
const quoteAnchor = {
  path: "/body/section[1]/blockquote[1]/p[1]/text()[1]",
  start: quoteStart,
  end: quoteStart + 6,
  occurrence: 2,
  resource: "chapter",
};

const DEFAULT_FRAME_TITLE = "Publication reader";

class Reader {
  frame = document.createElement("iframe");
  channel = new MessageChannel();
  layout = 0;

  async mount() {
    const { frame, channel } = this;
    frame.sandbox = "allow-scripts";
    frame.title = DEFAULT_FRAME_TITLE;
    frame.width = 760;
    frame.height = 360;
    frame.srcdoc = await (await fetch("/reader.html")).text();
    const loaded = new Promise(resolve => frame.onload = resolve);
    const main = document.querySelector("main");
    check(main, "missing main landmark");
    main.append(frame);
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

  frameTitle(title) {
    const trimmed = typeof title === "string" ? title.trim() : "";
    return trimmed ? `${DEFAULT_FRAME_TITLE}: ${trimmed}` : DEFAULT_FRAME_TITLE;
  }

  async open(candidate, resource, content = chapter) {
    const req = await this.request({ type: "open", scope: candidate, resource });
    if (req.type !== "read" || !this.accepts(this.channel.port1, req.scope) ||
        req.id !== scope.resource) return null;
    const mounted = await this.request({ type: "content", ...content });
    this.frame.title = this.frameTitle(content?.title);
    return mounted;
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
  check(view.frame.title === DEFAULT_FRAME_TITLE, "missing default frame title");
  const port = view.channel.port1;
  check(!await view.open(scope, "../other", { ...chapter, title: "Ignored" }),
    "foreign resource accepted");
  check(view.frame.title === DEFAULT_FRAME_TITLE, "foreign resource changed frame title");
  check(!await view.open({ ...scope, grant: 2 }, scope.resource, { ...chapter, title: "Ignored" }),
    "old grant accepted");
  check(view.frame.title === DEFAULT_FRAME_TITLE, "old grant changed frame title");
  const titled = await view.open(scope, scope.resource, { ...chapter, title: "  Chapter 1  " });
  check(titled?.isolated && titled.origin === "null" && titled.rejected === 0,
    "sandbox isolation failed");
  check(view.frame.title === `${DEFAULT_FRAME_TITLE}: Chapter 1`, "chapter frame title not updated");
  check(!await view.open({ ...scope, grant: 2 }, scope.resource, { ...chapter, title: "Stale" }),
    "old grant accepted");
  check(view.frame.title === `${DEFAULT_FRAME_TITLE}: Chapter 1`,
    "rejected open overwrote frame title");
  const blank = await view.open(scope, scope.resource, { ...chapter, title: "   " });
  check(blank?.isolated && blank.origin === "null" && blank.rejected === 0,
    "sandbox isolation failed");
  check(view.frame.title === DEFAULT_FRAME_TITLE, "blank title did not fall back");
  const untitled = await view.open(scope, scope.resource, { ...chapter, title: undefined });
  check(untitled?.isolated && untitled.origin === "null" && untitled.rejected === 0,
    "sandbox isolation failed");
  check(view.frame.title === DEFAULT_FRAME_TITLE, "missing title did not fall back");
  const untrusted = await view.open(scope, scope.resource, {
    title: "Untrusted Sample",
    blocks: [
      { tag: "script", text: "window.__xss = true", attrs: { src: "https://example.invalid/x.js" } },
      { tag: "img", attrs: { src: "x", onerror: "window.__xss = true" } },
      { tag: "div", children: [{ text: "Downgraded text", path: "/body/p[2]/text()[1]" }] },
    ],
  });
  check(untrusted?.isolated && untrusted.origin === "null" && untrusted.rejected === 3,
    "disallowed tags were not rejected or downgraded");
  check(view.frame.title === `${DEFAULT_FRAME_TITLE}: Untrusted Sample`,
    "untrusted chapter frame title not updated");
  const downgraded = await view.measure(760, {
    path: "/body/p[2]/text()[1]",
    start: 0,
    end: 10,
    occurrence: 2,
    resource: "chapter",
  });
  check(view.current(port, downgraded) && downgraded.text === "Downgraded",
    "downgraded text node was not indexed safely");
  const mounted = await view.open(scope, scope.resource);
  check(mounted?.isolated && mounted.origin === "null" && mounted.rejected === 0,
    "sandbox isolation failed");
  check(view.frame.title === `${DEFAULT_FRAME_TITLE}: ${chapter.title}`,
    "sample chapter frame title not updated");
  check((await view.measure(760, { ...anchor, occurrence: 1 })).type === "invalid",
    "wrong spine occurrence");
  const wide = await view.measure(760);
  check(view.current(port, wide), "missing initial geometry");
  const wideQuote = await view.measure(760, quoteAnchor);
  check(view.current(port, wideQuote) && wideQuote.text === "anchor" &&
    wideQuote.rects[0][1] > wide.rects[0][1], "multi-block quote geometry failed");
  const narrow = await view.measure(160);
  check(view.current(port, narrow) && !view.current(port, wide), "stale layout accepted");
  const narrowQuote = await view.measure(160, quoteAnchor);
  check(view.current(port, narrowQuote) && narrowQuote.text === "anchor" &&
    narrowQuote.rects[0][1] > wideQuote.rects[0][1], "secondary block did not reflow");
  for (const reply of [wide, narrow]) {
    check(reply.text === "target" && reply.rects.length === 1 &&
      reply.rects[0][2] > 0 && reply.rects[0][3] > 0, "invalid DOM range");
  }
  check(narrow.rects[0][1] > wide.rects[0][1], "anchor did not reflow");
  view.close();
  const next = new Reader();
  await next.mount();
  check(next.frame.title === DEFAULT_FRAME_TITLE, "replacement frame missing default title");
  next.layout = narrow.layout;
  check(!next.current(port, narrow), "old frame accepted after replacement");
  next.close();
  return [wide.rects[0], narrow.rects[0]];
}

class Painter {
  context = document.createElement("canvas").getContext("2d");
  worker = new Worker("/worker.js");
  layout = 1;
  held = new Set();

  async tile(row) {
    check(!this.held.size, "tile still on loan");
    const owner = this.worker;
    const reply = await exchange(owner, { type: "render", row, layout: this.layout });
    check(reply.type === "tile" && reply.row === row && reply.buffer.byteLength === 8192,
      "bad tile");
    const lease = { owner, ...reply };
    this.held.add(lease);
    return lease;
  }

  async finish(lease) {
    if (!this.held.delete(lease)) return false;
    const { owner, layout, buffer, row, id } = lease;
    lease.buffer = null;
    // The original owner may have been terminated. Never return a buffer
    // to its replacement, even if both workers issued the same numeric ID.
    if (owner !== this.worker) return false;
    const fresh = layout === this.layout;
    if (fresh) {
      const image = new ImageData(new Uint8ClampedArray(buffer), 64, 32);
      this.context.putImageData(image, 0, row * 32);
    }
    const reply = await exchange(owner, { type: "return", id, buffer }, [buffer]);
    check(reply.type === "returned" && reply.id === id && !buffer.byteLength, "return failed");
    return fresh;
  }
}

async function verifyWorker() {
  const painter = new Painter();
  const stale = await painter.tile(0);
  painter.layout++;
  check(!await painter.finish(stale), "stale paint");
  check(!painter.context.getImageData(8, 8, 1, 1).data[3], "stale pixels visible");
  const abandoned = await painter.tile(0);
  check(abandoned.reused, "discarded tile was not recycled");
  painter.worker.terminate();
  painter.worker = new Worker("/worker.js");
  check(!await painter.finish(abandoned) && !abandoned.buffer, "old worker accepted");
  for (const row of [0, 1]) {
    const tile = await painter.tile(row);
    check(tile.reused === Boolean(row), "unexpected buffer reuse");
    if (row === 1) {
      const reply = await exchange(painter.worker, { type: "return", id: tile.id - 1 });
      check(reply.type === "ignored", "duplicate return affected active lease");
    }
    check(await painter.finish(tile), "lost tile");
    check(!await painter.finish(tile), "duplicate release");
  }
  const pixels = painter.context.getImageData(0, 0, 64, 64).data;
  for (let i = 0; i < pixels.length; i += 4) {
    const x = (i / 4) % 64, y = Math.floor(i / 256);
    const expected = x >= 8 && x < 56 && y >= 8 && y < 56 ? [17, 85, 204, 255] : [0, 0, 0, 0];
    check(expected.every((v, k) => v === pixels[i + k]), "unexpected RGBA output");
  }
  painter.worker.terminate();
  check(!painter.held.size, "leaked host lease");
  return { verifiedPixels: pixels.length / 4, held: painter.held.size };
}

window.result = Promise.all([verifyBridge(), verifyWorker()]);
