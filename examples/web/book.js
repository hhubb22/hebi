const $ = id => document.getElementById(id);
const stage = $("stage"), state = document.body.dataset;
let active;

function notice(text, warning = false) {
  $("notice").textContent = text;
  $("notice").dataset.warning = warning;
}

const modalDialogs = new Set();
const FOCUSABLE = 'button:not(:disabled), a[href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

function restoreFocusTarget(trigger) {
  if (trigger?.isConnected && !trigger.disabled && trigger.getClientRects().length) return trigger;
  const contentsButton = $("contents");
  if (contentsButton?.isConnected && !contentsButton.disabled && contentsButton.getClientRects().length) {
    return contentsButton;
  }
  return stage;
}

function createModalDialog(dialog, { closeButton, onOpen, onClose } = {}) {
  let trigger = null;
  let restoreOnClose = true;
  let openState = false;

  function finishClose() {
    if (dialog.open || !openState) return;
    openState = false;
    const savedTrigger = trigger;
    const shouldRestore = restoreOnClose;
    trigger = null;
    restoreOnClose = true;
    onClose?.();
    if (shouldRestore) restoreFocusTarget(savedTrigger)?.focus({ preventScroll: true });
  }

  const controller = {
    isOpen: () => dialog.open,
    open({ trigger: opener = document.activeElement, focusTarget } = {}) {
      for (const other of modalDialogs) {
        if (other !== controller && other.isOpen()) other.close({ restoreFocus: false });
      }
      trigger = opener;
      restoreOnClose = true;
      openState = true;
      if (!dialog.open) dialog.showModal();
      onOpen?.();
      const target = typeof focusTarget === "function" ? focusTarget() : focusTarget;
      (target || closeButton)?.focus();
    },
    close({ restoreFocus = true } = {}) {
      if (!dialog.open && !openState) return;
      restoreOnClose = restoreFocus;
      if (dialog.open) dialog.close();
      finishClose();
    },
  };

  closeButton?.addEventListener("click", () => controller.close());
  dialog.addEventListener("click", event => {
    if (event.target === dialog) controller.close();
  });
  dialog.addEventListener("keydown", event => {
    if (event.key !== "Tab") return;
    const focusable = Array.from(dialog.querySelectorAll(FOCUSABLE))
      .filter(el => el.getClientRects().length > 0);
    if (!focusable.length) {
      event.preventDefault();
      return;
    }
    const first = focusable[0], last = focusable[focusable.length - 1];
    if (event.shiftKey) {
      if (document.activeElement === first || !dialog.contains(document.activeElement)) {
        event.preventDefault();
        last.focus();
      }
    } else if (document.activeElement === last || !dialog.contains(document.activeElement)) {
      event.preventDefault();
      first.focus();
    }
  });
  dialog.addEventListener("cancel", event => {
    event.preventDefault();
    controller.close({ restoreFocus: true });
  });
  dialog.addEventListener("close", finishClose);

  modalDialogs.add(controller);
  return controller;
}

const tocDialog = createModalDialog($("toc"), {
  closeButton: $("toc-close"),
  onOpen: () => $("contents").setAttribute("aria-expanded", "true"),
  onClose: () => $("contents").setAttribute("aria-expanded", "false"),
});

const detailDialog = createModalDialog($("detail"), {
  closeButton: $("detail-close"),
  onClose: () => {
    $("detail-title").textContent = "";
    $("detail-body").replaceChildren();
  },
});

const hasOpenModal = () => Array.from(modalDialogs).some(dialog => dialog.isOpen());

function contents(open, options) {
  if (open) {
    tocDialog.open({
      trigger: $("contents"),
      focusTarget: () => $("toc-nav").querySelector('[aria-current="true"]') || $("toc-close"),
    });
  } else {
    tocDialog.close(options);
  }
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
  detailDialog.close({ restoreFocus: false });
  stage.replaceChildren();
  contents(false, { restoreFocus: false });
  $("toc-list").replaceChildren();
  $("outline")?.remove();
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
      const reason = data.diagnostics?.entries.at(-1);
      const hints = {
        unsupported_version: "当前阅读器不支持此文档版本。",
        unsupported_feature: "此处使用了阅读器尚不支持的功能。",
        missing_resource: "文档缺少所需的章节或资源。",
        invalid_document: "文档结构有误，请检查文件是否完整。",
        integrity_failure: "文档内容未通过完整性校验。",
        access_denied: "此文档需要访问授权。",
        limit_exceeded: "文档超出了阅读器的资源限制。",
      };
      if (reason?.outcome === "rejected") {
        if (hints[reason.code]) $("hint").textContent = hints[reason.code];
        if (reason.cause === "no_text_anchor") $("hint").textContent = "此章节没有可定位的文字或可显示的图片。";
      }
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
    // The TOC may target a page more than once, or omit a repeated spine item.
    const first = new Map();
    function addLink({ index, label, depth, fragment }) {
      const link = document.createElement("button");
      link.type = "button";
      link.textContent = label || `第 ${index + 1} 页`;
      if (depth) link.style.paddingInlineStart = `${1 + Math.min(depth, 8)}em`;
      link.onclick = () => {
        contents(false, { restoreFocus: false });
        stage.focus({ preventScroll: true });
        render(index, fragment ? { fragment } : null, link);
      };
      $("toc-list").append(link);
      if (!first.has(index)) first.set(index, link);
    }
    book.first = first;
    meta.toc?.forEach(addLink);
    if (meta.tocSource === "spine") {
      const label = document.createElement("p");
      label.textContent = "目录不可用，以下按阅读顺序列出。";
      $("toc-list").prepend(label);
    }
    for (let i = 0; i < meta.pages; i++) {
      if (!first.has(i)) addLink({ index: i });
      if (meta.toc) {
        const slot = document.createElement("article");
        slot.style.order = meta.rtl ? -i : i;
        const label = document.createElement("span");
        label.textContent = first.get(i).textContent;
        slot.append(label);
        track.append(slot);
      }
    }
    render(meta.index, meta.focus);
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

function render(index, focus, link) {
  const book = active;
  if (!book?.meta || index < 0 || index >= book.meta.pages) return;
  if (book.index !== index || focus !== undefined) {
    book.focus = focus;
    book.link = link ?? book.first.get(index);
    book.meta.restored &&= book.index === undefined;
  }
  $("unavailable")?.remove();
  const frame = ++book.frame;
  const current = () => book === active && frame === book.frame;
  const epub = book.meta.format === "epub";
  $("outline")?.remove();
  $("page")?.querySelectorAll(".region").forEach(button => button.remove());
  detailDialog.close();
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
  function updatePosition() {
    $("position").value = `${index + 1} / ${book.meta.pages}`;
    $("toc-list").querySelector("[aria-current]")?.removeAttribute("aria-current");
    book.link.setAttribute("aria-current", "true");
  }
  function unavailable(message) {
    if (!current()) return;
    clearTimeout(book.timer);
    book.port?.close();
    book.port = null;
    book.meta.restored = false;
    const track = $("track"), slot = track.children[index];
    track.querySelector("iframe")?.remove();
    track.style.transform = `translateX(${-slot.offsetLeft}px)`;
    const panel = document.createElement("section");
    panel.id = "unavailable";
    const reason = document.createElement("p");
    reason.textContent = message;
    panel.append(reason);
    function action(label, run) {
      const button = document.createElement("button");
      button.textContent = label;
      button.onclick = run;
      panel.append(button);
    }
    action("返回目录", () => contents(true));
    if (book.focus?.fragment) action("打开章首", () => render(index, null));
    if (index + 1 < book.meta.pages) action("继续下一章", () => render(index + 1));
    slot.append(panel);
    $("less").disabled = $("more").disabled = true;
    updatePosition();
    notice("本章未显示，进度未更新", true);
    state.state = "unavailable";
  }
  let warning;
  const shown = () => {
    if (!current()) return;
    request({ type: "confirm", frame }, result => {
      if (!current() || result.stale) return;
      clearTimeout(book.timer);
      book.ready = true;
      updatePosition();
      $("mark").disabled = !book.selection;
      if (book.pdf) pageDetails(book);
      overlays(result);
      const progress = book.meta.restored ? "已恢复进度" : "进度已保存";
      if (!result.saved) notice("其他窗口正在记录进度", true);
      else notice(warning ? progress + " · " + warning : progress, !!warning);
      book.meta.restored = false;
      state.state = "ready";
    });
  };
  request({ type: "render", frame, index, layout, focus: book.focus }, ({ diagnostics, ...data }, pixels) => {
    if (!current()) return;
    if (epub && data.unavailable) {
      const reasons = {
        missing_member: "本章文件缺失。",
        missing_manifest_item: "找不到本章的替代资源。",
        cycle: "本章的替代资源存在循环引用。",
        media_type: "暂不支持本章的内容格式。",
        bad_encoding: "无法解码本章的内容。",
        no_text_anchor: "本章没有可显示的内容。",
        invalid_structure: book.focus?.fragment ? "无法定位到这个目录小节。" : "本章结构有误。",
      };
      unavailable(reasons[data.unavailable] ?? "暂时无法显示本章。");
      return;
    }
    const entries = diagnostics?.entries ?? [];
    if (entries.some(d => d.outcome === "degraded" &&
        (d.location.asset?.spine ?? d.location.spine) === data.occurrence)) {
      warning = "部分章节资源不可用";
    } else if (book.meta.tocSource === "spine") {
      warning = "目录不可用，已按阅读顺序列出";
    } else if (entries.some(d => d.stage === "navigation" && d.outcome === "degraded")) {
      warning = "部分目录链接不可用";
    } else if (entries.some(d => d.outcome === "recovered")) {
      warning = "已按兼容模式读取";
    }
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
        if (data.type === "imageError" && !mounted) {
          unavailable("此章图片无法解码或不可见。");
          return;
        }
        if (data.type === "shown" && !mounted) {
          mounted = true;
          if (book.focus?.point) {
            for (const id of data.sections) {
              const i = book.meta.toc.findIndex(entry => entry.index === index && entry.fragment === id);
              if (i >= 0) { book.link = $("toc-list").querySelectorAll("button")[i]; break; }
            }
          }
          shown();
        }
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
      link.type = "button";
      link.textContent = entry.text;
      link.onclick = () => {
        contents(false, { restoreFocus: false });
        stage.focus({ preventScroll: true });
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
    $("toc-nav").append(list);
  }
  // Keep the hit area in the same transformed quadrilateral as the pixels.
  function region(quad, entry, label) {
    const points = quad.map(project);
    const xs = points.map(p => p[0]), ys = points.map(p => p[1]);
    const left = Math.min(...xs), top = Math.min(...ys);
    const w = Math.max(...xs) - left, h = Math.max(...ys) - top;
    if (!w || !h) return;
    const button = document.createElement("button");
    button.type = "button";
    button.className = "region";
    button.setAttribute("aria-label", entry.alt || label);
    button.title = label;
    Object.assign(button.style, { left: `${left}px`, top: `${top}px`, width: `${w}px`, height: `${h}px`,
      clipPath: `polygon(${points.map(([x,y]) => `${x-left}px ${y-top}px`).join(",")})` });
    button.onclick = () => {
      select(null);
      $("destination")?.remove();
      $("detail-title").textContent = label;
      const body = $("detail-body");
      body.replaceChildren();
      for (const value of [entry.text, entry.alt]) {
        if (!value) continue;
        const line = document.createElement("p");
        line.textContent = value;
        body.append(line);
      }
      detailDialog.open({ trigger: button, focusTarget: () => $("detail-close") });
    };
    page.append(button);
  }
  for (const figure of details.figures) region(figure.quad, figure, "图片说明");
  for (const note of details.notes) {
    if (!note.text) continue;
    const [x,y,r,t] = note.rect;
    const quads = note.quads.length ? note.quads : [[[x,y],[r,y],[r,t],[x,t]]];
    for (const quad of quads) region(quad, note, "原文批注");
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
  detailDialog.close({ restoreFocus: false });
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
$("contents").onclick = () => contents(!tocDialog.isOpen());
$("close").onclick = () => closeBook();
$("open").onclick = $("another").onclick = () => $("file").click();
$("file").onchange = e => { open(e.target.files[0]); e.target.value = ""; };
window.addEventListener("dragover", e => e.preventDefault());
window.addEventListener("drop", e => { e.preventDefault(); open(e.dataTransfer.files[0]); });
window.addEventListener("pagehide", () => closeBook());
function key(key) {
  if (!active?.meta || hasOpenModal()) return;
  if (key === "Escape") {
    $("destination")?.remove();
  }
  if (key === "ArrowLeft" || key === "ArrowRight") {
    render(active.index + ((key === "ArrowLeft") === !!active.meta.rtl ? 1 : -1));
  }
}
window.addEventListener("keydown", e => { if (e.target.tagName !== "INPUT") key(e.key); });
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
