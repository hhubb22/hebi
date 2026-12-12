// Bind once to a fresh, static XHTML mount, before any host decoration.
class CfiMap {
  #root;
  #scope;
  #sources = new Map();
  #parts = new WeakMap();

  constructor(root, { occurrence, resource, texts }) {
    this.#root = root;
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

  hit(x, y) {
    const doc = this.#root.ownerDocument;
    const caret = doc.caretPositionFromPoint(x, y);
    if (!caret) return null;
    const range = doc.createRange();
    range.setStart(caret.offsetNode, caret.offset);
    return this.read(range);
  }
}
