// Executed by the native test adapters in the isolated reader context.
// Only the source endpoints and the user's actions come from the request.
function probe(action, arg) {
  const node = path => path.slice(0, -1).reduce((n, i) => n.childNodes[i], document.documentElement);
  const map = window.hebi;
  if (action === "flow") {
    const p = document.querySelector(arg);
    const center = (n, offset) => {
      const r = document.createRange();
      r.setStart(n, offset);
      r.setEnd(n, offset + 1);
      const { x, y, width, height } = r.getBoundingClientRect();
      if (!width || !height) throw Error("missing glyph");
      return [x + width / 2, y + height / 2];
    };
    const t = p.firstChild;
    const a = center(t, 0), b = center(t, 1);
    const c = arg === "p" ? center(p.nextElementSibling.firstChild, 0) : center(t, t.length - 1);
    if (b[0] > a[0] && Math.abs(b[1] - a[1]) < 2 && c[1] > a[1] + 2) return "horizontal-tb";
    if (b[1] > a[1] && Math.abs(b[0] - a[0]) < 2 && Math.abs(c[0] - a[0]) > 2)
      return c[0] < a[0] ? "vertical-rl" : "vertical-lr";
    throw Error("no line progression " + JSON.stringify({a, b, c}));
  }
  if (action === "font") {
    const item = document.querySelector("li");
    const r = document.createRange();
    r.selectNodeContents(item);
    getSelection().removeAllRanges();
    getSelection().addRange(r);
    const measure = () => Array.from(r.getClientRects(), rect => rect.width).join(",");
    const original = measure();
    const family = getComputedStyle(item).fontFamily;
    item.style.setProperty("font-family", "monospace", "important");
    const fallback = measure();
    item.style.removeProperty("font-family");
    if (original === fallback || measure() !== original || !family.includes("Franky Toys") ||
        !Array.from(document.fonts).some(f => f.family.includes("Franky Toys") && f.status === "loaded"))
      throw Error("no painted custom font");
    return { selected: getSelection().toString(), family };
  }
  if (action === "load") {
    const style = document.createElementNS(document.documentElement.namespaceURI, "style");
    style.textContent = "body, body * { font-family: HebiLate, monospace !important; }";
    document.head.append(style);
    const r = document.createRange();
    r.selectNodeContents(document.querySelector("p"));
    const before = map.geometry(r);
    const face = new FontFace("HebiLate", Uint8Array.from(atob(arg), c => c.charCodeAt(0)));
    document.fonts.add(face);
    window.loaded = null;
    face.load().then(() => document.fonts.ready).then(() => {
      window.loaded = String(map.geometry(r).rects) !== String(before.rects) && before.hit(1, 1) === null;
    }).catch(() => { window.loaded = false; });
    return true;
  }
  if (action === "ready") return window.loaded;
  if (action === "metrics") return [innerWidth, innerHeight, parseFloat(getComputedStyle(document.body).fontSize)];
  if (action !== "select" && action !== "ink") throw Error("unknown probe");
  if (action === "select" && !document.getElementById("matrix-selection")) {
    const style = document.createElementNS(document.documentElement.namespaceURI, "style");
    style.id = "matrix-selection";
    style.textContent = "::selection { color: #000; background-color: transparent; }";
    document.head.append(style);
  }
  const r = document.createRange();
  r.setStart(node(arg.start), arg.start.at(-1));
  r.setEnd(node(arg.end), arg.end.at(-1));
  const s = getSelection();
  s.removeAllRanges();
  if (action === "ink") {
    // UIKit draws native selection handles even with a transparent ::selection.
    // Sample a clean page before selecting or saving any of its ranges.
    map.reveal(r);
    // Register the CSS origin in the screenshot, outside the sampled text.
    let mark = document.getElementById("matrix-origin");
    if (!mark) {
      mark = document.createElementNS(document.documentElement.namespaceURI, "div");
      mark.id = "matrix-origin";
      mark.style.cssText = "position:fixed;left:8px;top:8px;width:4px;height:4px;background:#f0f;z-index:999;pointer-events:none";
      document.body.append(mark);
    }
    return new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => {
      const { x, y, width, height } = r.getBoundingClientRect();
      const ref = mark.getBoundingClientRect();
      resolve({ rect: [x, y, width, height], viewport: [innerWidth, innerHeight], mark: [ref.x, ref.y] });
    })));
  }
  s.addRange(r);
  const source = map.read(s.getRangeAt(0));
  if (source.kind !== "source") throw Error("lost selection");
  function edge(first) {
    const one = r.cloneRange();
    if (first) one.setEnd(one.startContainer, one.startOffset + 1);
    else one.setStart(one.endContainer, one.endOffset - 1);
    map.reveal(one);
    const geo = map.geometry(one);
    const [x, y, w, h] = geo.rects[0];
    const vertical = getComputedStyle(one.startContainer.parentElement).writingMode.startsWith("vertical");
    const fraction = first ? .2 : .8;
    const hit = geo.hit(x + w * (vertical ? .5 : fraction), y + h * (vertical ? fraction : .5));
    if (!w || !h || !hit?.start) throw Error("no caret " + JSON.stringify(geo.rects));
    return [...hit.start.node_path, hit.start.offset];
  }
  const start = edge(true), end = edge(false);
  const text = s.toString().replace(/\n+/g, "\n");
  const rect = r.getBoundingClientRect();
  return { hit: { occurrence: source.start.occurrence, start, end, text }, resource: source.start.resource,
    rect: [rect.x, rect.y, rect.width, rect.height], viewport: [innerWidth, innerHeight] };
}
