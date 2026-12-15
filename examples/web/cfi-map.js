// Bind once to a fresh, static XHTML mount, before any host decoration.
class CfiMap {
  static #layout = 0;
  static {
    const invalidate = () => CfiMap.#layout++;
    for (const event of ["resize", "pagehide"]) addEventListener(event, invalidate);
    for (const event of ["loading", "loadingdone", "loadingerror"]) document.fonts.addEventListener(event, invalidate);
  }

  #root;
  #fixed;
  #scope;
  #sources = new Map();
  #parts = new WeakMap();

  constructor(root, { occurrence, resource, texts, fixed }) {
    this.#root = root;
    this.#fixed = fixed;
    this.#scope = { occurrence, resource, unit: "Utf16CodeUnit" };
    let base = 0;
    for (const { path, text } of texts) {
      const node = path.reduce((parent, i) => parent?.childNodes[i], root);
      if (node?.nodeType !== Node.TEXT_NODE || node.data !== text || this.#parts.has(node)) {
        throw new Error("stale source map");
      }
      const source = { path, text, base, parts: [] };
      const part = { source, node, lo: 0, hi: text.length };
      source.parts.push(part);
      this.#sources.set(JSON.stringify(path), source);
      this.#parts.set(node, part);
      base += text.length;
    }
  }

  #valid(part) {
    return part && part.node.isConnected && this.#root.contains(part.node) &&
      part.node.data === part.source.text.slice(part.lo, part.hi);
  }

  #boundary(text, i) {
    return Number.isSafeInteger(i) && i >= 0 && i <= text.length &&
      !(i > 0 && i < text.length && text.codePointAt(i - 1) > 0xffff);
  }

  // Only a host-controlled split can propagate provenance to a new Text.
  split(node, at) {
    const part = this.#parts.get(node);
    if (!this.#valid(part) || !this.#boundary(node.data, at) || !at || at === node.length) return null;
    const next = { ...part, node: node.splitText(at), lo: part.lo + at };
    part.hi = next.lo;
    const parts = part.source.parts;
    parts.splice(parts.indexOf(part) + 1, 0, next);
    this.#parts.set(next.node, next);
    return next.node;
  }

  #dom(point) {
    const { occurrence, resource, unit, bias, node_path, offset } = point;
    const source = this.#sources.get(JSON.stringify(node_path));
    if (!source || occurrence !== this.#scope.occurrence || resource !== this.#scope.resource ||
        unit !== this.#scope.unit || !["After", "Before"].includes(bias) ||
        !this.#boundary(source.text, offset)) return null;
    const part = source.parts.find(({ lo, hi }) => lo <= offset && (offset < hi ||
      offset === hi && (bias === "Before" || hi === source.text.length)));
    return this.#valid(part) ? [part.node, offset - part.lo] : null;
  }

  project(start, end = null) {
    const a = this.#dom(start), b = end && this.#dom(end);
    if (!a || end && (!b || start.bias !== "After" || end.bias !== "Before")) return null;
    const range = this.#root.ownerDocument.createRange();
    range.setStart(...a);
    if (b) {
      range.setEnd(...b);
      if (range.collapsed || !this.#continuous(range)) return null;
    }
    return range;
  }

  // Checking just the endpoints or the visible string would let a replacement
  // or injected copy in the middle become a persistent selection.
  #continuous(range) {
    const walker = this.#root.ownerDocument.createTreeWalker(this.#root, NodeFilter.SHOW_TEXT);
    walker.currentNode = range.startContainer;
    let expected;
    do {
      const part = this.#parts.get(walker.currentNode);
      if (!this.#valid(part) || expected !== undefined && part.source.base + part.lo !== expected) return false;
      if (part.node === range.endContainer) return true;
      expected = part.source.base + part.hi;
    } while (walker.nextNode());
    return false;
  }

  #source(node, offset, bias) {
    const part = this.#parts.get(node);
    if (!this.#valid(part) || !this.#boundary(node.data, offset)) return null;
    return { ...this.#scope, node_path: part.source.path, offset: part.lo + offset, bias };
  }

  read(range, pointBias = "After") {
    const start = this.#source(range.startContainer, range.startOffset, range.collapsed ? pointBias : "After");
    const end = range.collapsed ? null : this.#source(range.endContainer, range.endOffset, "Before");
    if (!start || !["After", "Before"].includes(start.bias) ||
        !range.collapsed && (!end || !this.#continuous(range))) {
      return { kind: "session", range: range.cloneRange() };
    }
    return { kind: "source", start, end };
  }

  reveal(range) {
    const rect = range.getClientRects()[0];
    if (!rect) return;
    const dx = rect.left < 0 || rect.right > innerWidth ? rect.left + (rect.width - innerWidth) / 2 : 0;
    const dy = rect.top < 0 || rect.bottom > innerHeight ? rect.top + (rect.height - innerHeight) / 2 : 0;
    if (dx || dy) scrollBy(dx, dy);
  }

  // Never persist rectangles as anchors. Check the live range as well as
  // events: synchronous reflow can precede resize and font notifications.
  geometry(range) {
    const layout = CfiMap.#layout;
    const read = () => Array.from(range.getClientRects(), r => [r.x, r.y, r.width, r.height]);
    const key = rects => JSON.stringify([innerWidth, innerHeight, devicePixelRatio, scrollX, scrollY, rects]);
    const rects = read(), stamp = key(rects);
    return { rects, hit: (x, y) => {
      if (!this.#root.isConnected || CfiMap.#layout !== layout || key(read()) !== stamp) return null;
      return this.hit(x, y);
    } };
  }

  hit(x, y) {
    const doc = this.#root.ownerDocument;
    // Caret APIs can snap the empty facing slot to the nearest text.
    if (this.#fixed) {
      const r = this.#root.getBoundingClientRect();
      if (x < r.left || y < r.top || x >= r.right || y >= r.bottom) return null;
    }
    if (!doc.caretPositionFromPoint) {
      const range = doc.caretRangeFromPoint?.(x, y);
      return range ? this.read(range) : null;
    }
    const caret = doc.caretPositionFromPoint(x, y);
    if (!caret) return null;
    const range = doc.createRange();
    range.setStart(caret.offsetNode, caret.offset);
    return this.read(range);
  }
}

// Shared image-only chapter visibility checks across Web, Desktop, and iOS.
// Feature-detect checkVisibility for iOS 16 WebKit compatibility.
function isVisibleImage(img) {
  if (!img.naturalWidth || !img.naturalHeight) return false;
  if (typeof img.checkVisibility === "function") {
    if (!img.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
  } else {
    if (getComputedStyle(img).visibility !== "visible") return false;
    for (let node = img; node; node = node.parentElement) {
      if (getComputedStyle(node).opacity === "0") return false;
    }
  }
  const rect = img.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0 && rect.left < innerWidth && rect.top < innerHeight &&
    rect.right > 0 && rect.bottom > 0;
}

function hasVisibleImage(doc = document) {
  return Array.from(doc.images).some(img => img.complete && isVisibleImage(img));
}

async function hasDecodedVisibleImage(doc = document) {
  const images = Array.from(doc.images);
  const decoded = await Promise.allSettled(images.map(img => img.decode()));
  return images.some((img, i) => decoded[i].status === "fulfilled" && isVisibleImage(img));
}
