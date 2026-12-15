// This adapter and CfiMap are the only scripts in the opaque-origin frame.
// Resolve only the canonical declarations and URLs emitted by chapter/css.rs.
// Work in the inert XML document so no hebi-resource: URL reaches the loader.
function resources(root, assets, bytes) {
  const blobs = new Map(), sheets = new Map();
  addEventListener("pagehide", () => {
    for (const url of blobs.values()) URL.revokeObjectURL(url);
  }, { once: true });
  for (const [key, { type, start, end }] of Object.entries(assets)) {
    if (!/^hebi-resource:\d+-\d+$/.test(key) || !(bytes instanceof Uint8Array) ||
        !Number.isSafeInteger(start) || !Number.isSafeInteger(end) ||
        start < 0 || end < start || end > bytes.length) throw Error("invalid chapter asset");
    const slice = bytes.subarray(start, end);
    if (type === "text/css") sheets.set(key, new TextDecoder("utf-8", { fatal: true }).decode(slice));
    else blobs.set(key, URL.createObjectURL(new Blob([slice], { type })));
  }
  function resolve(key) {
    if (!blobs.has(key)) throw Error("unknown chapter asset");
    return blobs.get(key);
  }
  function adapt(css) {
    return css.replace(/(^|[;{])\s*-epub-(writing-mode|text-orientation):/g, "$1$2:")
      .replace(/text-orientation:\s*sideways-right\b/gi, "text-orientation: sideways")
      .replace(/url\('([^']+)'\)/g, (_, key) => `url('${resolve(key)}')`);
  }
  for (const link of root.querySelectorAll("link")) {
    const key = link.getAttribute("href");
    if (!sheets.has(key)) throw Error("unknown chapter stylesheet");
    const style = root.ownerDocument.createElementNS(root.namespaceURI, "style");
    style.textContent = sheets.get(key);
    link.replaceWith(style);
  }
  for (const el of root.querySelectorAll("style")) el.textContent = adapt(el.textContent);
  for (const el of [root, ...root.querySelectorAll("[style]")]) {
    if (el.hasAttribute("style")) el.setAttribute("style", adapt(el.getAttribute("style")));
  }
  for (const img of root.querySelectorAll("img[src]")) img.setAttribute("src", resolve(img.getAttribute("src")));
}

function fixedPage(root, { viewport: [width, height], slot, spread }) {
  const landscape = innerWidth > innerHeight;
  const pair = (slot === "Right" || slot === "Left") && (spread === "Both" ||
    (landscape ? spread === "Auto" || spread === "Landscape" : spread === "Portrait"));
  const scale = Math.min(innerWidth / width / (pair ? 2 : 1), innerHeight / height);
  const x = (innerWidth - width * scale) / 2 + (pair ? width * scale / 2 * (slot === "Right" ? 1 : -1) : 0);
  const y = (innerHeight - height * scale) / 2;
  // Clip the authored body, not its layout. A non-none background prevents
  // body color propagation to the canvas (including the empty facing slot).
  root.style.cssText += `; width:${width}px; height:${height}px; overflow:hidden;
    background-image:linear-gradient(transparent, transparent); clip-path:inset(0);
    transform-origin:0 0; transform:translate(${x}px, ${y}px) scale(${scale})`;
}

addEventListener("message", async ({ source, ports, data }) => {
  if (source !== parent || ports.length !== 1) return;
  const port = ports[0];
  const { chapter, font, bytes } = data;
  const xml = new DOMParser().parseFromString(chapter.xhtml, "application/xhtml+xml");
  resources(xml.documentElement, chapter.assets, bytes);
  const root = document.importNode(xml.documentElement, true);
  document.replaceChild(root, document.documentElement);
  const map = new CfiMap(root, chapter);
  const style = document.createElement("style");
  if (chapter.fixed) fixedPage(root, chapter);
  else style.textContent = `
    :where(body) { margin: 0; color: #292c26; font: ${font}px/1.72 Georgia, 'Liberation Serif', IPAGothic, serif;
      overflow-wrap: anywhere; padding-inline: 1px; }
    :where(p) { margin: 0; margin-block-end: 1em; }
    :where(img) { max-inline-size: 100%; max-block-size: 100vh; object-fit: contain; }
  `;
  style.textContent += `
    ::selection { background: #c9dfd2; }
    ::highlight(hebi) { background: #ffe190; color: #27291e; }
    a[data-hebi-link]:focus-visible { outline: 2px solid #1d4ed8; outline-offset: 2px; }
  `;
  document.head.append(style);
  // An authored body rule such as 1em outranks the default :where(body).
  if (!chapter.fixed && !chapter.imageOnly) document.body.style.fontSize = font + "px";
  document.addEventListener("click", event => {
    const link = event.target instanceof Element ? event.target.closest("a[data-hebi-link]") : null;
    if (!link) return;
    event.preventDefault();
    const raw = link.getAttribute("data-hebi-link");
    if (!/^\d+$/.test(raw)) return;
    const target = chapter.links?.[Number(raw)];
    if (!target || !Number.isSafeInteger(target.index)) {
      port.postMessage({ type: "navigate", index: null, fragment: null });
      return;
    }
    port.postMessage({ type: "navigate", index: target.index, fragment: target.fragment ?? null });
  });
  document.addEventListener("selectionchange", () => {
    if (chapter.fallback || chapter.imageOnly) return;
    const selection = getSelection();
    const hit = !selection.isCollapsed && map.read(selection.getRangeAt(0));
    port.postMessage({ type: "selection", range: hit?.kind === "source" ? hit : null });
  });
  document.addEventListener("keydown", event => {
    if (["ArrowLeft", "ArrowRight"].includes(event.key)) port.postMessage({ type: "key", key: event.key });
  });
  port.onmessage = ({ data }) => {
    const ranges = data.marks.map(({ start, end }) => map.project(start, end)).filter(Boolean);
    CSS.highlights.set("hebi", new Highlight(...ranges));
    if (data.clear) getSelection().removeAllRanges();
    if (data.restore && !chapter.focus && ranges.length && !chapter.fixed) map.reveal(ranges[0]);
  };
  // Force style resolution before awaiting the current FontFaceSet promise.
  root.getBoundingClientRect();
  const images = Array.from(document.images);
  const decoded = await Promise.allSettled(images.map(img => img.decode()));
  await document.fonts.ready;
  if (chapter.imageOnly && !images.some((img, i) => {
    if (decoded[i].status !== "fulfilled" || !img.naturalWidth || !img.naturalHeight ||
        !img.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    const rect = img.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0 && rect.left < innerWidth && rect.top < innerHeight
      && rect.right > 0 && rect.bottom > 0;
  })) {
    port.postMessage({ type: "imageError" });
    return;
  }
  const sections = [];
  if (chapter.focus && !chapter.fixed) {
    const range = map.project(chapter.focus);
    if (!range) throw Error("unmapped chapter focus");
    map.reveal(range);
    for (let el = range.startContainer.parentElement; el; el = el.parentElement) {
      if (el.id) sections.push(el.id);
    }
  }
  requestAnimationFrame(() => requestAnimationFrame(() => port.postMessage({ type: "shown", sections })));
}, { once: true });
