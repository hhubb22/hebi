# Web 宿主示例

## 打开本地文件

从仓库根目录运行下面两条命令，使用[固定 Rust 工具链](../CONTRIBUTING.md#本地开发)和 Node.js 24.22.2。手动阅读不需要 npm 或 Playwright。

```sh
cargo build --locked --release --target wasm32-unknown-unknown --target-dir target --example web_reader
node examples/web/serve.mjs
```

用 Chromium 或 Edge 打开 `http://127.0.0.1:4173/`，选择或拖入一本书。没有样书时可打开仓库自带的 [controls.pdf](../tests/fixtures/ocr/controls.pdf)。点「下一页」，搜索 `Native heading`，点「高亮」。看到「高亮已保存」后刷新，重新选择同一文件，应回到第 2 页，标题有一条黄色高亮。下方扫描图中的文字无法直接搜索，浏览器没有调用 [OCR](desktop-ocr.md)。用 Ctrl+C 停止服务。

- EPUB 在「目录」中按线性阅读顺序列出各章。选中文字后点「高亮」，用 − / + 改字号。固定版式按作者视口裁剪，不可改字号。RTL 书的下一章在左侧，左箭头前进，右箭头后退，正文不强制竖排。
- PDF 可点击单个字形，或查找本页文字并选中首处匹配，区分大小写，忽略普通空格。可缩放到适配大小的 50% 至 200%，每次顺时针旋转 90°。绿色表示当前选区，黄色表示高亮。有明确坐标的本页 `XYZ` 目录项可点击定位。点原有高亮批注或有结构说明的图片可读详情，按 Esc 关闭。
- [本地服务](../examples/web/serve.mjs)只返回固定资源。原件不上传、不修改。进度和批注由当前浏览器的 [IndexedDB](sidecar.md) 保存，按来源、文件名和内容摘要区分。更换端口、改名、修改文件或清除站点数据后不能恢复原记录。多窗口打开同一文件时只由最后取得写入权的窗口记录进度；同时标记同一处时保留先提交的一条并提示冲突。

此示例只读公开文件，限制为 32 MiB、最多 4096 个章节或页面。EPUB 的[静态章节](epub-static.md#在浏览器和-webview-中显示)只接收本次挂载的包内样式、图片和字体，不加载网络资源或出版物脚本。进度定位到章节，高亮另存源范围。PDF 使用[简单字体文本层](pdf-glyphs.md)和[页面合成](pdf-graphics.md)，不调用浏览器 PDF 查看器。单页按最多 256 行一块绘制，在高分屏上按约 800 万像素和单边 8192 像素限制采样密度。无法打开时先核对输入范围、WASM 构建和浏览器站点存储权限。

## 浏览器复验

先构建上述 `web_reader`，无需启动固定端口服务。需要 Python 3.10+ 和 Playwright Core。以下命令安装默认的 Chromium Headless Shell；如已有 Edge，可跳过第二条并设置环境变量 `HEBI_BROWSER=msedge`。只有最后一条需要按[样例说明](m1-fixtures.md)放置外部原件，并安装可绘制片假名的系统字体（本次使用 IPAGothic）。

```sh
npm install --prefix target/web-test --ignore-scripts --no-audit --no-fund playwright-core@1.64.1
node target/web-test/node_modules/playwright-core/cli.js install chromium --only-shell
python -B scripts/verify_m1.py --host web --driver node examples/web/reading.mjs
node examples/web/pdf-controls.mjs
python -B scripts/verify_m1.py --external --host web --driver node examples/web/reading.mjs
```

[驱动](../examples/web/reading.mjs)为每例启动临时回环服务和新浏览器上下文。各例都应返回 `status: pass` 且退出码为 0。`frameSha256` 取自实际截图。可将 `HEBI_SCREENSHOTS` 设为已存在的目录保留截图。`firstPaintMs` 从发送 Open 算到首次显示确认和进度事务返回，包含 WASM 实例化和读文件，不是物理屏幕耗时。

Linux Chromium 156.0.8078.4 的同一构建通过 **4/4 EPUB 和 5/5 PDF**，另有两份自带对照。EPUB 在初始、改字号、变视口、迟到字体、重开五个阶段各反查 20/20；PDF 在初始、缩放、旋转和重开各反查 20/20。Windows Edge 159.0.4402.55 此前只验证过 `rtl`、`offset` 和两份自带对照。WebView2 和 WKWebView 单独验收。

| 输入 | 检查结果 |
| --- | --- |
| `rtl`、`writing`、`orientation`、`font` | 核对 RTL 实际槽位和阅读顺序、横竖排方向、四组字形朝向及 FrankyToys 实际绘制。详见[逐锚重放与 FXL、IDPF 补测](epub-static.md#四本主样例和-20-个锚)。 |
| `simple`、`incremental` | 从 Canvas 取样核对实线、虚线、矩形和曲线，命中 `Hello World`；增量版只从最新修订查到 `Have`，查不到 `Need`。 |
| `offset` | 文件头 656，逻辑偏移 4248，物理偏移 4904。选中 `PDF 2.0`，缩放、旋转、切换到 DPR 2、重开后核对高亮与 5 个字形范围。 |
| `annotation`、`utf8` | 点黄色外观内部显示泰文，点外部关闭。另核对多语言标题、图片像素及 `ActualText` / `Alt`，三个本页目录项分别落在原始 y=769、717、736。 |
| `mini`、`multipage` | 分别核对跨行内节点的 `Blue moon` 和前后翻页的页对象 3→4→3，首尾按钮不可越界。 |

[PDF 驱动](../examples/web/pdf.mjs)按同一显示帧的变换、字形和页面详情点击，逐个比较页对象、源坐标和命中结果。[补充检查](../examples/web/pdf-controls.mjs)从自建 PDF 的 `CropBox [7 17 291 220]`、`UserUnit 1.5` 和视口独立计算预期，DPR 1.375，四个方向的矩形边界最大偏差 0.488 设备像素，点击反投影最大偏差 0.863。另测[受保护预览](pdf-standard.md#离线复验)和[翻页与保存竞态](sidecar.md#web-翻页与保存竞态回放)，不计入主样例。

可用 `cargo tree --locked --target wasm32-unknown-unknown --edges normal` 复查 [WASM 构建依赖](../Cargo.lock)。本次字体读取用 `pdfrum-type1 0.6.0`、`read-fonts 0.44.0`，图形和瓦片由 Hebi 绘制。没有链接 PDFium、MuPDF 或系统 PDF 引擎。

[阅读界面](../examples/web/book.js)只接收当前打开实例和布局帧的结果。[章节适配器](../examples/web/chapter.js)用独立消息通道和 [CFI 映射](epub-cfi.md)交接选区。[Worker](../examples/web/book-worker.js)串行调用 [Rust 阅读会话](../examples/web/reading.rs)，像素只从 WASM 复制并转移给主线程。经两次动画帧回调确认显示后才保存当前位置。驱动另测损坏输入、旧通道、双窗口冲突、在途关闭和快速连续变换。正常关闭检查会话预留归零；强制终止时销毁独立 Worker 和 WASM 实例，不能从已销毁的实例读取计数。

## 单独运行桥接探针

从仓库根目录运行。需要 [Rust 工具链](../CONTRIBUTING.md#本地开发)、Node.js、npm 和已安装的 Microsoft Edge。Playwright Core 只装在构建目录中。运行器在回环地址的临时端口提供五个固定资源，结束时关闭浏览器和服务。已安装 Google Chrome 时也可设置环境变量 `HEBI_BROWSER=chrome`。

```sh
rustup run 1.100.1 cargo build --locked --release --target wasm32-unknown-unknown --example web_cpu
npm install --prefix target/web-test --ignore-scripts --no-audit --no-fund playwright-core@1.56.1
node examples/web/run.mjs
```

[运行器](../examples/web/run.mjs)输出浏览器版本、宽窄视口下的两个 DOM 矩形和 Worker 结果。检查第二个矩形的纵坐标是否增大，以及 `verifiedPixels: 4096` 和 `held: 0`。断言失败或等待消息超过十秒会以非零状态退出。

若提示找不到 `web_cpu.wasm`，检查第一条命令是否构建了 `web_cpu` 示例，并确认 Cargo 将文件输出到了 `target/wasm32-unknown-unknown/release/examples/`。若自定义了 `CARGO_TARGET_DIR`，为第一条命令加上 `--target-dir target` 后重跑。

## 资源隔离与像素交接

- [主线程](../examples/web/probe.js) 将带 `title` 属性的沙箱 `<iframe>` 挂载在宿主 `<main>` 地标内，并为每个视图建立独立 MessageChannel。宿主只接受当前通道、打开实例、快照、授权代次、spine 出现序号和资源 ID 对应的请求。验证越界资源名、过时授权和旧 iframe 结果被拒绝。
- [隔离帧](../examples/web/reader.html) 只运行固定适配脚本，外层文档结构固定为 `<main><article>`。沙箱不允许同源访问，CSP 默认拒绝资源加载。`content` 消息携带显式章节标题与有序语义块树，适配层仅使用 `document.createElement` 与 `document.createTextNode` 构造白名单元素（`h1`–`h6`、`p`、`blockquote`、`ul`、`ol`、`li`、`section`、`aside`、`em`、`strong`、`code`），限制最大嵌套深度，不解析原始 HTML 字符串，也不接受任何不可信属性、事件处理器或 URL；不在白名单内的标签会被拒绝或降级为纯文本节点（顶层包在 `<p>` 内）。通过显式标题与白名单语义元素而非纯文本或误用结构标签表达层级关系，可避免 [WCAG 2.2 失败项 F2](https://www.w3.org/WAI/WCAG22/Techniques/failures/F2) 与 [F43](https://www.w3.org/WAI/WCAG22/Techniques/failures/F43)。实测帧的来源为 `null`，读取父文档被拒绝。所有文本节点按结构路径（如 `/body/p[1]/text()[1]`）注册到 `nodes` 映射，以 UTF-16 半开区间建立 Range，锚点之前含非 BMP 字符。缩窄视口后仍须命中多块章节中的同一段文字，矩形须换行，旧布局代次不可提交。跨进程 iframe 可能先收到查询再完成尺寸变更，因此在子帧内用 ResizeObserver 等待实际宽度。
- [Worker](../examples/web/worker.js) 分两次调用 [Rust WASM](../examples/web_cpu.rs) 绘制 64 × 32 的 RGBA8 瓦片，每次只允许一个在途租借。WASM 线性内存中的像素先复制到可转移的 ArrayBuffer，原表面立即显式释放，重复释放必须失败。主线程写入 Canvas 后转移归还，双方验证转移后原缓冲长度为零。
- 改变布局代次后丢弃旧瓦片并回收缓冲。持有另一张待提交瓦片时执行 Worker.terminate()，替换执行器后再处理旧结果，禁止提交或将旧缓冲归还给新执行器。新执行器需独立完成两张瓦片并复用归还的缓冲。逐像素比对 64 × 64 的固定蓝色方块与透明背景，确认没有剩余宿主租借。

## 如何解读输出

视口从 760 缩至 160 CSS 像素时，锚点可能从 `[397.96875, 4, 48, 16]` 变为 `[0, 76, 48, 16]`。矩形依次表示相对视口的横坐标、纵坐标、宽度和高度。字体度量会影响具体坐标，判断重排时应比较纵坐标并核对文字。

示例使用固定的白名单语义块树载荷、受控资源和固定绘制命令。它覆盖浏览器桥接、语义 DOM 构造与调度，尚未接入完整 EPUB 渲染、受保护内容授权服务和持久定位协议。回收计数反映应用持有的引用，不能用于推算浏览器的垃圾回收时间。Firefox、Safari 和移动端仍需独立验证。

## 出版物脚本隔离测试

**阅读器只显示静态内容。** 两个浏览器都能在移除 iframe 时停止样例心跳并取消图片请求，但撤权和关闭没有清除来源存储。分配新端口可以隔开两次打开，不能证明旧数据已删除。上例的 `null` 来源也不能满足两个 spine 文档共享独立来源的要求。以下测试仅运行固定脚本。要验证获准的 EPUB、作者回退和 `navigator.epubReadingSystem`，请运行[独立临时宿主](epub-scripting.md)。

### 离线复现

从仓库根目录运行[独立入口](../examples/web/script-host.mjs)，无需 WASM。使用 Node.js 24.22.2、Playwright Core 1.64.1。以下安装命令只读 npm 缓存并写入 `target/web-test`，与上面的静态示例使用不同版本。若缓存缺失，需事先备好对应包和浏览器；不要移除 `--offline`。默认使用 Playwright 已安装的 Chromium Headless Shell。

```sh
npm install --prefix target/web-test --offline --ignore-scripts --no-audit --no-fund https://registry.npmjs.org/playwright-core/-/playwright-core-1.64.1.tgz
node examples/web/script-host.mjs
```

已安装 Edge 的 Windows 环境可用 PowerShell 运行同一入口：

```powershell
$env:HEBI_BROWSER = 'msedge'
node examples/web/script-host.mjs
```

[测试宿主](../examples/web/script-host.js)与[固定文档](../examples/web/script-document.js)仅使用 `127.0.0.1`。四个临时端口分别代表主应用、同一用户的两个打开实例 A 和 B，以及接收对照请求的 `witness`。没有请求拦截器。`requests`、`failures` 是浏览器事件，`received` 是各服务实际收到的请求，两者须分开看。输出 `STATIC ONLY` 且退出码为 0 表示复现下表，**不是脚本能力通过**。断言不符或单次等待超过 10 秒时退出码非零，先核对版本、CSP 事件和请求记录。

### 支持矩阵

Linux Chromium 156.0.8078.4 和 Windows Edge 159.0.4402.55 均为无头模式，各连续三次得到相同结论。端口和心跳总数随运行变化。

| 条件 | 两端实测 | 结论 |
| --- | --- | --- |
| 默认关闭 | 未传测试授权时只显示静态替代文本，子帧数和 A、B 收到的请求数均为 0。 | 样例可用 |
| 打开实例 | A 的两帧使用 `allow-scripts allow-same-origin`，第二帧读到第一帧的正文和两个存储标记。B 读不到 A 的 DOM，B 和应用均未读到 A 的标记。三帧读取应用 DOM 均报 `SecurityError`。 | 本次不同端口可隔离 DOM 和 Web Storage，未验证长期来源分配 |
| 嵌套容器 | 仅允许 `allow-scripts`，来源为 `null`，`frameElement` 为空。读取父文档、另一 spine、主应用的 DOM 均被拒绝。内部画布扩大到 1024 × 512 后外层正文不变，容器客户区仍为 180 × 90 CSS 像素。 | 仅限该容器样例 |
| 消息与清理 | 宿主核对消息窗口、来源、授权标记及限定长度的心跳字符串。用第二帧的绑定检查同源第一帧的真实消息，宿主拒绝接收。撤权 A、关闭 B 均先使旧消息失效，再移除对应帧；各观察 300 毫秒，原始心跳均不再增加。两笔在途图片均报 `net::ERR_ABORTED`，服务端挂起数依次为 2、1、0；撤权 A 时 B 继续心跳。 | 样例可用；不代表真实授权服务或内存回收时限 |
| 元素和 API | A 的同源图片加载成功；异源图片及经同源 302 转向对照端的图片均报告 `csp`。`fetch` 触发 `connect-src`，未在浏览器请求列表出现。 | 所测请求受限 |
| 子帧自身导航 | 点击两条文档链接：直接导航和经同源 302 导航均触发主应用 `frame-src`。A 收到两种 302 的首跳，`witness` 全程只收到一次顶层 `/control`，没有收到来自测试子帧的请求。 | 仅验证这些回环路径，未证明所有联网方式均可阻断 |
| 存储生命周期 | 顺序为 `[localStorage, sessionStorage]`。撤权 A 后在同一标签页复用原来源读到 `['/first', '/first']`。关闭 B 和原标签页后，在同一浏览器上下文的新标签页复用 B 来源读到 `['/other', null]`。 | **阻断**：不允许持久化时不能只靠移除 iframe 或更换来源 |

`worker-src`、表单、弹窗和下载限制在此仅有策略配置，未验证实际行为。未测 Service Worker、Blob URL 撤销、其他存储介质、浏览器重启、其他浏览器内核及移动端。按[宿主与权限](architecture.md#宿主与权限)的要求，受限路径仍需静态替代，不能据此声明支持 spine 或容器级出版物脚本。
