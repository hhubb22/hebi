// This adapter and CfiMap are the only scripts in the opaque-origin frame.
addEventListener("message", ({ source, ports, data }) => {
  if (source !== parent || ports.length !== 1) return;
  const port = ports[0];
  const { chapter, font } = data;
  const xml = new DOMParser().parseFromString(chapter.xhtml, "application/xhtml+xml");
  const root = document.importNode(xml.documentElement, true);
  document.replaceChild(root, document.documentElement);
  const map = new CfiMap(root, chapter);
  const style = document.createElement("style");
  style.textContent = `
    body { margin: 0; color: #292c26; font: ${font}px/1.72 Georgia, 'Liberation Serif', serif;
      overflow-wrap: anywhere; padding: 0 1px; }
    p { margin: 0 0 1em; }
    ::selection { background: #c9dfd2; }
    ::highlight(hebi) { background: #ffe190; color: #27291e; }
  `;
  document.head.append(style);
  document.addEventListener("selectionchange", () => {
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
    if (data.restore && ranges.length) {
      const rect = ranges[0].getBoundingClientRect();
      if (rect.bottom > innerHeight) scrollBy(0, rect.top - innerHeight / 3);
    }
  };
  requestAnimationFrame(() => requestAnimationFrame(() => port.postMessage({ type: "shown" })));
}, { once: true });
