# 从 EPUB 挂载一个静态章节

浏览器、WebView 和原生后端都从 [Publication](../src/epub/publication.rs) 取得阅读顺序，共用同一份 UTF-8 XHTML、正文源路径与包内资源。`Container::read` 返回未经处理的出版物字节，不能直接接到内容请求上。

## 接入多视图会话

使用[阅读会话](navigation.md)时，执行器调用 `Content::read(&job)`，把 `Input::Epub(input)` 中的结果送回提交队列。每次交付正文或资源时都要调用 `reader.chapter(view_id, &input, now)`，用完整 URL 查询返回的 `Chapter.assets`。视图不符、重绘、翻页、关窗或撤权后取不到旧章。跨队列保留章节时，须将它计入在途预算并持有独立租借。宿主仍需执行下述表面隔离与缓存清理。

## 单独使用 StaticView

1. 使用与当前 `Session` 绑定的固定源打开 `Container` 和 `Publication`。到达 `Ready` 后，每个视图调用一次 `publication.static_view(access)`。公开打开用 `Access::Public(&session)`；凭许可打开用 `Access::Licensed { session, lease, now }`，每次调用都要传当前单调时钟值。
2. 在执行器调用 `view.mount(access, occurrence, &cancel)`，取得 `MountId`。只读取目标章节、所需回退和它直接或经样式引用的资源。提交时调用 `view.chapter(access, id)`，按 `application/xhtml+xml` 解析 `xhtml`，不要当作 HTML 片段插入主文档。
3. 在隔离表面禁用脚本、网络、文件访问与自主导航。截获 `hebi-resource:` 请求，按**当前视图与挂载**调用 `view.resource(access, id, url)`，完整匹配 URL，按返回的 `media_type` 交付字节，不嗅探类型。拒绝其他地址，不把原始包路径当作授权。桥接时还要核对消息来源，不能只信 URL。若转换为 Blob URL，宿主负责限制生命周期并撤销。
4. 切章会先释放本视图的旧挂载，包括新章加载失败的情形。离开阅读面调用 `view.unmount()`。换源、关闭或撤权时销毁表面、视图和宿主缓存；旧代次不能凭新许可继续使用。接口只能阻止后续交付，不能撤回宿主已复制的字节。

`Chapter.occurrence` 是包括非线性项的零基 spine 序号；`path` 是实际选中的内容成员名。进度要按出现序号区分，不能只用文件名。`texts` 的 `path` 从原文 `html` 元素开始，逐层取零基子节点下标，空白和注释也计数。已删节点用空注释占位。`data-hebi-link` 是 `links` 数组下标：纯片段留在本次出现，显式路径取首个线性出现，没有线性项才取非线性项。抵达后按解码后的 ID 查询 `fragments`。

## 在浏览器和 WebView 中显示

[示例宿主](../examples/web/book.js)每次换章、改字号或变更视口都新建不允许同源访问的 iframe 和消息通道。父页面只接收当前打开实例与当前帧的回执。子帧只运行[固定适配器](../examples/web/chapter.js)和 [CfiMap](../examples/web/cfi-map.js)，不允许出版物脚本。[CSP](../examples/web/chapter.html)默认拒绝加载，仅为样式开放内联声明、为字体和图片开放 `blob:`，不开放联网或读取本地文件。

- 父页面一次交付 `{chapter, font, bytes}` 和一个端口。`chapter.assets` 用本次挂载的完整 URL 作键；各项的 `type` 来自清单，`start..end` 是同一 `Uint8Array` 的半开字节区间。无资源时可以没有 `bytes`。只接入 Rust 重新生成的 XHTML 和 CSS，不能直接传原件。适配器在挂入 DOM 前展开包内样式表、绑定本帧的 Blob URL，离开时撤销。
- 内联样式、`style` 和包内 CSS 中的 `-epub-writing-mode`、`-epub-text-orientation` 转成标准声明，`sideways-right` 按 `sideways` 处理。触发布局并等待当前字体集和图片解码。纯图章须至少有一张解码成功且与视口相交的可见图片，才经两次动画帧回调报告 `shown`。这不是所需字体确实参与绘制的证明。
- `fixed` 为真时按 `[宽, 高]` 的 `viewport` 等比缩放并裁剪，不把作者的正文强行排到视口宽度。只在明确指定 `Left` 或 `Right` 且 `spread` 允许时保留对侧空槽；`Auto` 在横屏允许。其余情况居中单页。示例一次只挂一章，不合成两个有内容的页面。
- 高亮保存源端点，不存屏幕坐标。先用 `map.reveal(range)` 在两个轴上滚动到目标，再取 `map.geometry(range)` 的 `rects` 与 `hit(x, y)`。坐标相对章节视口，单位为 CSS 像素。换帧、字体加载或几何变化后丢弃旧结果，按源端点重投影；固定版式的空槽和裁剪区不能命中正文。

## IDPF 字体只在章节资源路径上还原

`Publication::open` 读取可选的 `META-INF/encryption.xml`。只支持 `http://www.idpf.org/2008/embedding` 声明的包内 SFNT 字体。`CipherReference` 按容器根目录解析，规范化后必须指向清单中的字体。越界和未声明路径返回 `InvalidPath`，重复登记返回 `DuplicatePath`，其他方案或非字体资源返回 `UnsupportedEncryption`。IDPF 混淆不授予访问权，也不代表支持 Adobe 变体或 LCP。

挂载时先完成 ZIP 解包与校验，再按[包唯一标识](../src/epub/publication/obfuscation.rs)还原已声明字体的前 1040 字节，短文件处理全部字节。未声明字体、其他资源和原件不变。还原后须能解析字形映射和轮廓表，否则该资源记录 `Missing::ObfuscatedFont`，不交付损坏数据。实际选面和字形命中见[原生文字行](epub-lines.md)。

## 支持边界

- `progression` 不改变逻辑阅读顺序。`layout`、`spread` 采用包级默认值和 itemref 覆盖，`slot` 只提示合成槽位。预分页 XHTML 需要正整数宽高的 `viewport`。本接口不做分页、字形绘制、CFI 或显示确认。
- 仅接受包内相对路径与清单声明的类型。支持常见正文元素、`img`、头部样式表、内联声明、简单选择器与 `@font-face`。保留书写模式、文字朝向等排版声明，包括 `-epub-` 前缀。CSS 的单个 `url()` 相对于所在 XHTML 或 CSS 解析。不支持 `@import`、嵌套规则、多源字体、CSS 转义与任意函数。未知元素、属性和声明可能被丢弃。
- 普通 PNG、JPEG、GIF、WebP、TrueType/OpenType、WOFF、WOFF2 仅检查类型与文件头，解码仍须限额。[单图 SVG](epub-images.md) 可转换为受控图片。一般 SVG 和 MathML 排版尚未实现。声明 `scripted` 的章节优先走 manifest 回退，没有时要求正文 `noscript`；不运行出版物代码。
- 缺件或能力不足时，沿作者的 `fallback` 最多检查 8 项并检测环路。章节不可用返回 `chapter::Error::Unavailable`，宿主可调用 `publication.toc(&cancel)` 返回目录。局部资源缺失见 `Chapter.missing`。损坏、取消、源变化和超限不靠回退掩盖。除容器与 XML 限制外，单次挂载对成员大小、路径和引用等合计扣减 16 MiB，最多 256 个资源和 256 个缺失条目；这不是进程峰值内存保证。

## 复验

从仓库根目录运行 `cargo test --locked --test epub`。按[离线样例说明](m1-fixtures.md)准备完整语料后，运行 `python -B scripts/verify_m0.py`。脚本在临时目录打包 7 本基线书和 7 本章节对照。[测试](../tests/epub.rs)核对正文源路径、RTL、重复 spine、前缀样式、字体、固定版式和作者回退。需要重开选区时另见 [CFI 与 DOM 映射](epub-cfi.md)。

`ocf-font_obfuscation` 应还原出与普通 Lobster.ttf 摘要相同的字体。单字 `T` 的字形编号为 51，行首 `Th` 塑形后为编号 152 的连字，覆盖两个 UTF-16 码元。`ocf-font_obfuscation_bis` 故意更换了包标识，同一份字体应被拒绝，不能把替代字体计为还原成功。

### 四本主样例和 20 个锚

按 [Web 宿主说明](web-host.md#浏览器复验)构建 `web_reader` 并安装 Playwright Core 和 Chromium。另需上述 W3C 展开目录和可绘制片假名的系统字体。以下命令从仓库根目录运行，每例应退出 0，报告中 `status` 为 `pass`，同轮 `build` 一致。可将 `HEBI_SCREENSHOTS` 设为已存在的目录保留截图。

```sh
for c in rtl writing orientation font; do
  python -B scripts/verify_m1.py --case "$c" --host web --driver node examples/web/reading.mjs || exit 1
done
```

**WKWebView 和 WebView2 重放步骤**：从空的测试存储开始，在各自宿主中用同版本原件、同一套静态适配器和本机资源桥重做下表。记录宿主与内核版本、构建和输入摘要、实际字体、外层及正文视口、DPR、截图和命中坐标。按[清单](../scripts/m1.json)的 `actions` 顺序操作；页序从 1 起，源路径和 `occurrence` 从 0 起。

| 样例 | 操作与判断 | Linux Chromium 156.0.8078.4 实测 |
| --- | --- | --- |
| `rtl` | 前进三次，点目录第 3 项。核对活动槽与正文所属章节、所有槽位的实际横坐标和横排行进方向。 | 1→2→3→4→3，回到 `EPUB/content_003.xhtml`。初始四槽的 x 依次为 151、−667、−1485、−2303；正文横排。 |
| `writing` | 前进两次再后退。取测试段头两个字及末字的矩形中心，判断行内方向和换行方向。 | 1→2→3→2。横排行的 y 从 301.88 增至 341.42；两页直排的 x 分别为 421.66→342.56 和 239.89→318.98。 |
| `orientation` | 进入第二章，沿 `vertical-rl` 逐列选「テ」和「T」。检查字形上横笔是朝上还是转向右侧。 | mixed、upright、sideways、sideways-right 的顺时针角度依次为 0/90、0/0、90/90、90/90。 |
| `font` | 选中完整列表项，核对子帧实际收到的字体摘要、SFNT 轮廓表和该行使用的字体。 | 匹配 `EPUB/fonts/FrankyToys.otf`，SHA-256 前缀 `f917acf2e196`，表 `glyf`，列表项使用自定义字体 `FRANKYTOYSRUS`，报告 52 个字形。 |

1. 依 `anchors` 顺序逐个选中并保存高亮。再次访问时必须找到两个端点都相同的**已恢复高亮**，不能用同字串代替。每次从首字前段、末字后段分别做光标命中，核对源章节、两个节点路径、UTF-16 半开区间和选中文本。跨段换行按一个 LF 记录。
2. 依次复测初始状态、字号 23→25 px、缩窄视口、延迟字体重排、刷新后重开同一文件。迟到字体由测试宿主提供：每章先用等宽回退排版，再加载仓库内的 `LiberationSans-Regular.ttf`，等待字体就绪并重新测量。确认至少一段几何已变、此前有效的几何查询已失效。重开后核对进度、总高亮数以及各章所有范围。旧通道的选区不能激活新页的高亮按钮。
3. [驱动](../examples/web/epub.mjs)逐锚输出 `hits`；`evidence.layouts` 按阶段和章节记录字体、正文视口、字号、重排矩形和每个端点的坐标与滚动量。[绘制检查](../examples/web/epub-paint.mjs)只改变选中字的颜色，从截图分离字形笔画；字体证据来自 Chromium 的 `CSS.getPlatformFontsForNode`。没有此接口时，用平台字体检查工具或同一字串在包内字体、强制回退下的字形像素对照验证。仅有声明、下载或加载成功不能通过。

本次 Web 为 **4/4**，五个阶段各 **20/20**（5 + 4 + 8 + 3），不是 100 个不同位置。外层 1120×780→470×820，正文 661×430→406×511，DPR 1。默认正文为 Liberation Serif，片假名为 IPAGothic；迟到的 Liberation Sans 使 `rtl` 首段宽度从 390.08 变为 275。例如 `unusual` 首字的 `[x,y,宽,高]` 依次为 `[249,67.55,13,29]`、`[269,73,14,32]`、`[269,116,14,32]`、`[248,118,14,28]`、`[249,107.09,13,29]`。这些数值用于定位差异，不是跨平台像素阈值。**WKWebView、WebView2 未在此运行**；各自按[宿主结果格式](m1-fixtures.md#接入宿主)独立交付，不能复制 Web 回执。

### 补充样例（不计入 4/4 和 20/20）

下面直接调用同一阅读驱动，每本书独立打开。重放时检查 `fxl` 的首两页、两本 IDPF 的正文引语及参照图。三个结果各自应为 `pass`。

```sh
PYTHONPATH=scripts python -B - <<'PY'
import json, subprocess, tempfile
from pathlib import Path
from verify_m0 import EPUB, package
with tempfile.TemporaryDirectory() as folder:
    for case, book in [('fxl', 'lay-fxl-page-spread-right'), ('idpf', 'ocf-font_obfuscation'),
                       ('idpf-bis', 'ocf-font_obfuscation_bis')]:
        path = Path(folder) / (book + '.epub')
        package(EPUB / book, path)
        request = dict(host='web', case=case, path=str(path))
        subprocess.run(['node', 'examples/web/reading.mjs'], input=json.dumps(request).encode(), check=True)
PY
```

- `fxl`：900×600 视口裁剪 1200×600 的正文。实测首张绿色页从 x=330.5 开始，左槽空白；下一张粉色页从 x=8 开始、宽 645，正文仍宽 860。左空槽和第二页右边界外 4 px 都是纸色 `[255,254,250]`，都不能命中；两页正文能命中并使用 `STIXTwoText-Regular`。
- `idpf`：引语使用自定义 `Lobster-Regular`（37 个字形），桥接后字体摘要前缀 `c2f345d8def9`。`idpf-bis` 未交付字体，实测使用系统 `LiberationSerif`（39 个字形）。两本的 295×25 参照图均解码成功，不能把图中文字算作引语的字体证据。
