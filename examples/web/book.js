const $ = id => document.getElementById(id);
const stage = $("stage"), state = document.body.dataset;
let active;

function notice(text, warning = false) {
  $("notice").textContent = text;
  $("notice").dataset.warning = warning;
}

function contents(open) {
  if (open) $("detail")?.remove();
  $("toc").hidden = !open;
  $("contents").setAttribute("aria-expanded", String(open));
}

function closeBook(failed = false) {
  const book = active;
  active = null;
  if (book) {
    book.port?.close();
    clearTimeout(book.timer);
    book.pending.clear();
    if (failed || !book.meta) book.worker.terminate();
    else {
      // Drain already submitted writes. Retire the worker even if it hung.
      book.worker.onmessage = ({ data }) => {
        if (data.id === "close") {
          clearTimeout(timeout);
          book.worker.terminate();
        }
      };
      const timeout = setTimeout(() => book.worker.terminate(), 3000);
      book.worker.postMessage({ id: "close", command: { type: "close" } });
    }
  }
  delete state.format;
  state.state = failed ? "error" : "idle";
  $("detail")?.remove();
  stage.replaceChildren();
  contents(false);
  $("toc").replaceChildren();
  $("query").value = $("title").textContent = $("position").value = $("stats").textContent = "";
  $("headline").textContent = failed ? "无法打开文档" : "打开一本书";
  $("hint").textContent = failed ? "请检查文件是否完整，或选择其他未加密的 EPUB 或 PDF。" : "将 EPUB 或 PDF 拖到这里，或从设备中选择。";
}

function request(command, callback) {
  const id = ++active.serial;
  active.pending.set(id, callback);
  active.worker.postMessage({ id, command });
  return id;
}

function open(file) {
  if (!file) return;
  closeBook();
  state.state = "loading";
  $("headline").textContent = "正在打开…";
  $("hint").textContent = file.name;
  const worker = new Worker("/book-worker.js", { type: "module" });
  const book = active = { worker, serial: 0, lastSave: 0, pending: new Map(), frame: 0, zoom: 1, font: 23, rotation: 0 };
  book.timer = setTimeout(() => { if (active === book) closeBook(true); }, 15000);
  worker.onerror = () => { if (active === book) closeBook(true); };
  worker.onmessage = ({ data }) => {
    if (book !== active) return;
    const callback = book.pending.get(data.id);
    book.pending.delete(data.id);
    if (data.error) {
      closeBook(true);
      if (data.error.includes("file size")) $("hint").textContent = "请选择不超过 32 MiB 的文件。";
      return;
    }
    callback?.(data.result, data.pixels);
  };
  request({ type: "open", file }, meta => {
    if (!meta.pages || meta.pages > 4096) {
      closeBook(true);
      $("hint").textContent = "请选择包含 1 至 4096 个章节或页面的文档。";
      return;
    }
    book.meta = meta;
    state.format = meta.format;
    $("title").textContent = file.name;
    $("turn").dir = meta.rtl ? "rtl" : "ltr";
    const track = document.createElement("div");
    if (meta.toc) {
      const strip = document.createElement("div");
      strip.id = "strip";
      track.id = "track";
      strip.append(track);
      stage.append(strip);
    }
    for (let i = 0; i < meta.pages; i++) {
      const link = document.createElement("button");
      link.textContent = meta.toc?.[i] || `第 ${i + 1} 页`;
      link.onclick = () => { contents(false); render(i); };
      $("toc").append(link);
      if (meta.toc) {
        const slot = document.createElement("article");
        slot.style.order = meta.rtl ? -i : i;
        const label = document.createElement("span");
        label.textContent = link.textContent;
        slot.append(label);
        track.append(slot);
      }
    }
    render(meta.index);
  });
}

function select(value) {
  active.selection = value;
  $("mark").disabled = !value || !active.ready;
  if (active.pdf) drawOverlay();
}

function overlays(result, clear = false) {
  if (clear) select(null);
  const book = active;
  if (result.marks) {
    book.marks = result.marks;
    $("stats").textContent = `${result.count} 条高亮`;
  }
  if (book.pdf) {
    drawOverlay();
    if (!clear) reveal(book.selection?.pdf ?? book.marks[0]);
  } else book.port.postMessage({ marks: book.marks, clear, restore: book.meta.restored });
}

function render(index) {
  const book = active;
  if (!book?.meta || index < 0 || index >= book.meta.pages) return;
  const frame = ++book.frame;
  const current = () => book === active && frame === book.frame;
  const epub = book.meta.format === "epub";
  $("detail")?.remove();
  $("outline")?.remove();
  $("annotations")?.remove();
  $("page")?.querySelectorAll(".region").forEach(button => button.remove());
  book.port?.close();
  book.port = book.pdf = null;
  book.ready = false;
  book.marks = [];
  if (book.index !== index || epub) book.selection = null;
  book.index = index;
  state.state = "rendering";
  $("mark").disabled = true;
  $("prev").disabled = index === 0;
  $("next").disabled = index + 1 === book.meta.pages;
  $("size").value = epub ? `${book.font} px` : `${Math.round(book.zoom * 100)}%`;
  $("less").disabled = epub ? book.font <= 15 : book.zoom <= .5;
  $("more").disabled = epub ? book.font >= 39 : book.zoom >= 2;
  notice("正在排版…");
  clearTimeout(book.timer);
  book.timer = setTimeout(() => { if (current()) closeBook(true); }, 15000);
  const layout = { width: Math.max(1, Math.min(1000, stage.clientWidth)), height: Math.max(1, stage.clientHeight),
    dpr: devicePixelRatio, zoom: book.zoom, rotation: book.rotation };
  const shown = () => {
    if (!current()) return;
    request({ type: "confirm", frame }, result => {
      if (!current() || result.stale) return;
      clearTimeout(book.timer);
      book.ready = true;
      $("position").value = `${index + 1} / ${book.meta.pages}`;
      $("toc").querySelector("[aria-current]")?.removeAttribute("aria-current");
      $("toc").children[index].setAttribute("aria-current", "true");
      $("mark").disabled = !book.selection;
      if (book.pdf) pageDetails(book);
      overlays(result);
      notice(!result.saved ? "其他窗口正在记录进度" : book.meta.restored ? "已恢复进度" : "进度已保存", !result.saved);
      book.meta.restored = false;
      state.state = "ready";
    });
  };
  request({ type: "render", frame, index, layout }, (data, pixels) => {
    if (!current()) return;
    if (epub) {
      if (data.fixed) {
        $("size").value = "固定版式";
        $("less").disabled = $("more").disabled = true;
      }
      const track = $("track"), slot = track.children[index];
      track.querySelector("iframe")?.remove();
      track.style.transform = `translateX(${-slot.offsetLeft}px)`;
      const iframe = document.createElement("iframe");
      iframe.title = slot.textContent;
      iframe.sandbox = "allow-scripts";
      iframe.src = "/chapter.html";
      const { port1, port2 } = new MessageChannel();
      book.port = port1;
      let mounted = false;
      port1.onmessage = ({ data }) => {
        if (!current()) return;
        if (data.type === "shown" && !mounted) { mounted = true; shown(); }
        if (data.type === "selection") select(data.range && { epub: data.range });
        if (data.type === "key") key(data.key);
      };
      iframe.addEventListener("load", () => {
        if (current()) iframe.contentWindow.postMessage({ chapter: data, font: book.font, bytes: pixels },
          "*", pixels ? [port2, pixels.buffer] : [port2]);
      }, { once: true });
      slot.append(iframe);
    } else {
      book.pdf = data;
      drawPage(data, pixels);
      requestAnimationFrame(() => requestAnimationFrame(shown));
    }
  });
}

function drawPage({ width, height, rows, dpr }, pixels) {
  const page = document.createElement("div");
  page.id = "page";
  page.style.width = `${width / dpr}px`;
  page.style.height = `${height / dpr}px`;
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const overlay = canvas.cloneNode();
  overlay.id = "overlay";
  const context = canvas.getContext("2d");
  for (let y = 0; y < height; y += rows) {
    const bytes = new Uint8ClampedArray(pixels.buffer, 4 * y * width, 4 * width * Math.min(rows, height - y));
    context.putImageData(new ImageData(bytes, width), 0, y);
  }
  canvas.onclick = e => {
    const r = canvas.getBoundingClientRect();
    lookup({ type: "hit", point: [(e.clientX - r.x) * width / r.width, (e.clientY - r.y) * height / r.height] });
  };
  page.append(canvas, overlay);
  stage.replaceChildren(page);
  stage.scrollLeft = (stage.scrollWidth - stage.clientWidth) / 2;
  stage.scrollTop = (stage.scrollHeight - stage.clientHeight) / 2;
}

function pageDetails(book) {
  const { matrix, details, dpr } = book.pdf;
  const transform = new DOMMatrix(matrix);
  const page = $("page");
  const project = ([x, y]) => {
    const p = transform.transformPoint({ x, y });
    return [p.x / dpr, p.y / dpr];
  };
  if (details.title) $("title").textContent = details.title;
  if (details.outline.length) {
    const list = document.createElement("section");
    list.id = "outline";
    list.textContent = "本页目录";
    for (const entry of details.outline) {
      const link = document.createElement("button");
      link.textContent = entry.text;
      link.onclick = () => {
        contents(false);
        select(null);
        $("destination")?.remove();
        const [x, y] = project(entry.xyz);
        const dot = document.createElement("span");
        dot.id = "destination";
        dot.style.left = `${x}px`;
        dot.style.top = `${y}px`;
        dot.title = entry.text;
        page.append(dot);
        dot.scrollIntoView({ block: "center", inline: "center" });
        notice("已定位到目录位置");
      };
      list.append(link);
    }
    $("toc").append(list);
  }
  const pageWidth = book.pdf.width / dpr, pageHeight = book.pdf.height / dpr;
  const minTarget = 24;
  function showDetail(entry, label, returnFocus) {
    select(null);
    $("destination")?.remove();
    $("detail")?.remove();
    const card = document.createElement("aside");
    card.id = "detail";
    card.setAttribute("role", "status");
    const close = document.createElement("button");
    close.setAttribute("aria-label", "关闭详情");
    close.textContent = "×";
    close.onclick = () => { card.remove(); returnFocus?.focus(); };
    const title = document.createElement("strong");
    title.textContent = label;
    card.append(close, title);
    for (const value of [entry.text, entry.alt]) {
      if (!value) continue;
      const line = document.createElement("p");
      line.textContent = value;
      card.append(line);
    }
    $("reader").append(card);
  }
  // Merge multi-quad entries and expand small hit boxes to at least 24x24 CSS px.
  function region(quads, entry, label) {
    const projected = quads.map(quad => quad.map(project));
    const points = projected.flat();
    if (!points.length) return null;
    const xs = points.map(p => p[0]), ys = points.map(p => p[1]);
    const rawLeft = Math.min(...xs), rawTop = Math.min(...ys);
    const rawW = Math.max(...xs) - rawLeft, rawH = Math.max(...ys) - rawTop;
    if (!rawW || !rawH) return null;
    const w = Math.min(pageWidth, Math.max(rawW, minTarget));
    const h = Math.min(pageHeight, Math.max(rawH, minTarget));
    const left = Math.max(0, Math.min(pageWidth - w, rawLeft + (rawW - w) / 2));
    const top = Math.max(0, Math.min(pageHeight - h, rawTop + (rawH - h) / 2));
    const button = document.createElement("button");
    button.className = "region";
    button.setAttribute("aria-label", entry.alt || label);
    button.title = label;
    const style = { left: `${left}px`, top: `${top}px`, width: `${w}px`, height: `${h}px` };
    if (projected.length === 1 && rawW >= minTarget && rawH >= minTarget) {
      style.clipPath = `polygon(${projected[0].map(([x, y]) => `${x - left}px ${y - top}px`).join(",")})`;
    }
    Object.assign(button.style, style);
    button.onclick = () => showDetail(entry, label, button);
    page.append(button);
    return button;
  }
  const items = [];
  for (const figure of details.figures) {
    const button = region([figure.quad], figure, "图片说明");
    items.push({ entry: figure, label: "图片说明", button });
  }
  for (const note of details.notes) {
    if (!note.text) continue;
    const [x, y, r, t] = note.rect;
    const quads = note.quads.length ? note.quads : [[[x, y], [r, y], [r, t], [x, t]]];
    const button = region(quads, note, "原文批注");
    items.push({ entry: note, label: "原文批注", button });
  }
  if (items.length) {
    const list = document.createElement("section");
    list.id = "annotations";
    list.textContent = "本页批注与图片";
    for (const { entry, label, button } of items) {
      const link = document.createElement("button");
      const summary = entry.alt || entry.text;
      link.textContent = summary ? `${label}：${summary}` : label;
      link.onclick = () => {
        contents(false);
        showDetail(entry, label, button || $("contents"));
      };
      list.append(link);
    }
    $("toc").append(list);
  }
}

function reveal(range) {
  if (!range) return;
  const { glyphs, dpr } = active.pdf;
  const [a, , b] = glyphs[range.start].quad;
  stage.scrollLeft = (a[0] + b[0]) / (2 * dpr) - stage.clientWidth / 2;
  stage.scrollTop = (a[1] + b[1]) / (2 * dpr) - stage.clientHeight / 2;
}

function drawOverlay() {
  const canvas = $("overlay"), ctx = canvas.getContext("2d");
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  function paint({ start, end }, color) {
    ctx.fillStyle = color;
    ctx.beginPath();
    for (const { quad } of active.pdf.glyphs.slice(start, end)) {
      ctx.moveTo(...quad[0]);
      for (const p of quad.slice(1)) ctx.lineTo(...p);
      ctx.closePath();
    }
    ctx.fill();
  }
  for (const range of active.marks) paint(range, "#ffe190");
  if (active.selection) paint(active.selection.pdf, "#b8ddcf");
}

function lookup(command) {
  if (!active?.ready || !active.pdf) return;
  $("detail")?.remove();
  $("destination")?.remove();
  const frame = active.frame;
  request({ ...command, frame }, ({ range, matches }) => {
    if (active.frame !== frame) return;
    select(range && { pdf: range });
    if (command.type === "query") {
      reveal(range);
      notice(matches ? `找到 ${matches} 处` : "本页没有匹配的文字");
    }
  });
}

$("mark").onclick = () => {
  const { selection, frame } = active;
  $("mark").disabled = true;
  notice("正在保存…");
  const id = request({ type: "highlight", selection, frame }, result => {
    // A later save on the same page already includes all earlier commits.
    if (frame !== active.frame || id < active.lastSave) return;
    active.lastSave = id;
    overlays(result, active.selection === selection);
    if (result.conflict) {
      state.state = "conflict";
      notice("保存冲突，已保留先前的高亮", true);
    } else notice(result.existing ? "此处已有高亮" : "高亮已保存");
  });
};
$("find").onsubmit = e => { e.preventDefault(); lookup({ type: "query", text: $("query").value }); };
$("rotate").onclick = () => { active.rotation = (active.rotation + 90) % 360; render(active.index); };
for (const [name, step] of [["less", -1], ["more", 1]]) {
  $(name).onclick = () => {
    if (active.meta.toc) active.font += step * 2;
    else active.zoom += step * .25;
    render(active.index);
  };
}
$("prev").onclick = () => render(active.index - 1);
$("next").onclick = () => render(active.index + 1);
$("contents").onclick = () => contents($("toc").hidden);
stage.addEventListener("pointerdown", () => contents(false));
$("close").onclick = () => closeBook();
$("open").onclick = $("another").onclick = () => $("file").click();
$("file").onchange = e => { open(e.target.files[0]); e.target.value = ""; };
window.addEventListener("dragover", e => e.preventDefault());
window.addEventListener("drop", e => { e.preventDefault(); open(e.dataTransfer.files[0]); });
window.addEventListener("pagehide", () => closeBook());
function key(key) {
  if (!active?.meta) return;
  if (key === "Escape") {
    contents(false);
    $("detail")?.remove();
    $("destination")?.remove();
  }
  if (key === "ArrowLeft" || key === "ArrowRight") {
    render(active.index + ((key === "ArrowLeft") === !!active.meta.rtl ? 1 : -1));
  }
}
function editable(target) {
  return !!(target?.isContentEditable ||
    target?.closest?.("input, textarea, select, [contenteditable=''], [contenteditable='true'], [contenteditable='plaintext-only']"));
}
window.addEventListener("keydown", e => {
  if (e.defaultPrevented || e.isComposing || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
  if (editable(e.target)) return;
  if ((e.key === "ArrowLeft" || e.key === "ArrowRight") && (!getSelection()?.isCollapsed || active?.selection?.epub)) return;
  key(e.key);
});
function resize() {
  if (active?.meta) render(active.index);
}
window.addEventListener("resize", resize);
function watchDensity() {
  matchMedia(`(resolution: ${devicePixelRatio}dppx)`).addEventListener("change", () => {
    watchDensity();
    resize();
  }, { once: true });
}
watchDensity();
