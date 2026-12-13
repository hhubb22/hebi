# EPUB 2 目录、正文与封面复验

[PS-279](https://linear.app/kakenhe/issue/PS-279) 在 Web 阅读器中直接打开了 calibre 英文快速入门原件，14 个阅读条目和 22 个 NCX 跳转均可用。公开合成对照只改一个封面链接，兼容模式保留另外 156 项和全部 32 个阅读条目。**私人原件与 iOS、Desktop 的独立结果见[宿主记录](epub-hosts.md)**。以下数字只统计本页所列公开输入。

## Web 实测

2026-12-13 在 Git `d20ce5b` 基础上合入两张工单及宿主修复后运行。Docker Linux x86-64，Rust 1.100.1，Python 3.11.2，zlib 1.2.13，Node.js 24.22.2，Playwright Core 1.64.1，Chromium Headless Shell 156.0.8078.4。release `web_reader.wasm` 的 SHA-256 为 `7ff6ee83c26ccfed8da287c2337b7dd09ca99e5c8451d349a42785b7562765eb`。使用公开读取权限 `public`，仅加载本地文件，未测授权内容、出版物脚本或其他浏览器。

- [双模式探针](../scripts/compat.mjs)用原始字节核对打开成功时的修订摘要，在 800 × 600 布局下生成首章。下表三本书另核对全部目录项的顺序、层级、标签、目标索引和片段。加上后文的 15 份 EPUBCheck 输入，36 组结果符合预期，含 12 组预期拒绝。
- [Chromium 驱动](../scripts/epub_browser.mjs)用 1120 × 780 视口跑默认兼容模式。从文件选择器打开，按 spine 逐项向后翻到底，再回退一章，核对位置、实际挂载成员、正文非空和首尾按钮。逐个点击原目录的有效入口，核对当前按钮与章节。目标带片段时，在隔离帧中找 ID 处或之后首个可读字符，核对视口位置和返回的定位点。
- 每本书各刷新重开四次，分别核对首项、末项、首个有章内定位点的小节和带高亮的正文。在字号控件从 23 px 调至 25 px 前后检查高亮处的实际计算字号和同一段文字的 CSS 高亮范围，重开后再确认高亮。浏览器使用临时上下文，进度写入该次测试的 IndexedDB。

| 输入和 SHA-256 前缀 | 严格 / 兼容 | 阅读条目 | NCX 点击成功 / 原始节点 | 其中含片段 | 图像与正文 |
| --- | --- | ---: | ---: | ---: | --- |
| [calibre 英文原件](https://github.com/kovidgoyal/calibre/blob/b65e4e8ac81bca5d5fac9befa5c407e8f673ce38/resources/quick_start/eng.epub) `9cff6ebae4c0` | 正常 / 正常 | 14/14 | 22/22 | 9 | 首项 SVG 引用 JPEG，解码后可见。末项是文字，正文第 4 项高亮 |
| `valid.epub` `2d7604dc6283` | 正常 / 正常 | 32/32 | 157/157 | 125 | 首项 SVG 引用 PNG，末项仅含 img，中间 30 章有文字 |
| `lost-cover.epub` `29f33bcbb6bf` | 导航拒绝 / 导航降级 | 32/32 | 156/157 | 125 | 与正常对照相同。原首个 NCX 目标文件缺失，封面内容本身完好 |

[生成器](../scripts/epub_samples.py)使用自建双色图和短句。两本书仅 `toc.ncx` 中的 `front.xhtml` 与 `missing.xhtml` 不同。`valid` 表示全部链接有效。两端复验浏览器截图的左右取样值分别为 RGB (240, 40, 16) 和 (16, 96, 224)，正文第 2 项选中 `Blue moon`。失效样本中，Web 在 156 个有效节点后另补“第 1 页”，实测可从这里跳回图像封面。补列项不算原 NCX 跳转。真实 calibre 原件也有一个未被 NCX 引用的封面，同样补列。

### ZIP 目录与失效链接的组合对照

第三份合成书 `legacy-zip.epub`（`e719023d7dcc`）保留 `lost-cover` 的全部文件内容，增加 `META-INF/` 和 `Assets/` 两个空目录。两个目录的 Deflate 数据均为 `03 00`，展开长度和 CRC 为零。39 个成员的本地头与中央目录标志均为 `0x0816`，首项 `mimetype` 仍用 Stored。三个对照均使用相同的 `body {font-size:1em}` 作者样式。

修复前，兼容模式在探测阶段报 `unsupported_feature`。修复后增加的两组 WASM 对照均通过。严格模式拒绝并报告 `epub_stored_flags`。兼容模式同时报告 Stored 和 Deflate 标志恢复及目录降级，并保留 32 个阅读条目与 156 个有效跳转目标。公开样本合计 38 组，含 13 组预期拒绝。该组合不再重复浏览器点击，集成运行情况见[宿主记录](epub-hosts.md)。

## 规范与上游校验预期

[OPF 2.0.1 第 2.4 节](https://idpf.org/epub/20/spec/OPF_2.0.1_draft.htm#Section2.4)规定线性阅读顺序由 spine 给出。`linear="no"` 标记辅助内容。按[第 2.4.1.2 节](https://idpf.org/epub/20/spec/OPF_2.0.1_draft.htm#Section2.4.1.2)，出版物须声明 NCX 媒体类型并由 `spine@toc` 引用该项，导航目标须落在 OPS 内容文档。规范建议阅读系统支持 NCX 激活链接。它没有要求用失效的 NCX 项重排正文。

下表“预期”取自 EPUBCheck `6000e8e2e9d2625af371bad953993772f0dd8860` 的 [OCF](https://github.com/w3c/epubcheck/blob/6000e8e2e9d2625af371bad953993772f0dd8860/src/test/resources/epub2/ocf-publication.feature#L18-L104)、[NCX](https://github.com/w3c/epubcheck/blob/6000e8e2e9d2625af371bad953993772f0dd8860/src/test/resources/epub2/ncx-publication.feature#L21-L63) 和 [OPF](https://github.com/w3c/epubcheck/blob/6000e8e2e9d2625af371bad953993772f0dd8860/src/test/resources/epub2/opf-publication.feature#L96-L126) 用例。离线沙箱未安装 Java 和 Maven，没有运行 EPUBCheck 程序。两列 Hebi 结果来自 Node 调用 WASM，正常表示生成首章且无诊断，不能推断文件合规或整本可读。

| EPUBCheck 输入 | 上游预期 | Hebi 严格 | Hebi 兼容 |
| --- | --- | --- | --- |
| `minimal`、`ocf-minimal-valid.epub`、`ncx-uid-spaces-valid` | 无错误或警告 | 正常 | 正常 |
| `ncx-label-empty-valid` | USAGE 下 NCX-006 两次，无其他错误或警告 | 拒绝目录 | 无可用标签，按 spine 列出 |
| `ncx-id-duplicate-error`、`ncx-id-syntax-invalid-error` | RSC-005 分别两次、一次 | 正常 | 正常 |
| `ncx-pagetarget-type-error`、`ncx-uid-mismatch-error` | 分别 RSC-005、NCX-001 | 正常 | 正常 |
| `ncx-link-to-non-ops-error`、`ncx-missing-resource-error` | 分别 RSC-010、RSC-007 | 拒绝目录 | 各保留一个正文入口 |
| `opf-spine-missing-error`、`opf-spine-toc-attribute-missing-error` | 各 RSC-005 | 加载 OPF 时拒绝 | 同左 |
| `opf-spine-toc-attribute-to-non-ncx-error` | OPF-050 和 CHK-008 | 加载 OPF 时拒绝 | 同左 |
| `opf-spine-itemref-repeated-error` | OPF-034 | 正常，保留三项 | 同左 |
| `opf-fallback-non-resolving-error` | OPF-040 和 RSC-032 | 首章拒绝 | 同左 |

Hebi 的严格模式约束读取过程。构造可点击目录需要标签和可解析的目标，因此严格模式会拒绝空标签。[NCX 读取器](../src/epub/publication/epub2.rs)只展开 navMap，未执行 NCX ID 唯一性与语法、pageTarget 枚举或 UID 一致性校验。重复 spine 项保留独立出现序号，按资源去重会改变重开位置。最后一例中，作者的图片替代链指向未声明 ID，另有不支持的样式资源。该章仅含图片，最终以 `no_text_anchor` 拒绝。

## 参考实现与恢复取舍

以下是固定提交的**源码观察**。未运行 Readium 或 calibre 应用，表中的封面转换逻辑只说明 calibre 如何生成文件。

| 实现 | 目录与资源替代 | 封面 |
| --- | --- | --- |
| Readium Kotlin [`89b96c2`](https://github.com/readium/kotlin-toolkit/blob/89b96c20c447d0aec17db57a06456b7decffde4c/readium/streamer/src/main/java/org/readium/r2/streamer/parser/epub/EpubParser.kt#L173-L209) | 先非空 NAV 集合，后 NCX，最后空集合。指定 toc 才按 ID 查找，缺省时按媒体类型。[ResourceAdapter](https://github.com/readium/kotlin-toolkit/blob/89b96c20c447d0aec17db57a06456b7decffde4c/readium/streamer/src/main/java/org/readium/r2/streamer/parser/epub/ResourceAdapter.kt#L72-L142) 递归生成 alternates，构造替代链接时用访问过的 ID 截断环路 | 根据 cover ID 或 cover-image 属性加 cover 关系 |
| Readium Swift [`ec0291e`](https://github.com/readium/swift-toolkit/blob/ec0291e53be8351aa28b822b7508e80909412972/Sources/Streamer/Parser/EPUB/EPUBManifestParser.swift#L68-L87) | NAV 的目录为空或缺失时合并 NCX，无 landmarks 时可用 guide。[OPFParser](https://github.com/readium/swift-toolkit/blob/ec0291e53be8351aa28b822b7508e80909412972/Sources/Streamer/Parser/EPUB/OPFParser.swift#L152-L271) 保持 spine 主链接，把找到的替代项放入 alternates | 从 cover 元数据或 cover-image 属性标记 |
| Readium TypeScript [`19dc738`](https://github.com/readium/ts-toolkit/blob/19dc7380c9b2b17a59c911b245b71e66c10e1d90/shared/src/publication/Publication.ts#L93-L120) | 此处只核对 getCover | 依次在 links、resources、readingOrder 找 cover 关系，再按同样顺序找位图或 SVG |
| calibre [`b65e4e8`](https://github.com/kovidgoyal/calibre/blob/b65e4e8ac81bca5d5fac9befa5c407e8f673ce38/src/calibre/ebooks/oeb/reader.py#L320-L645) | NCX 按 toc ID 查找，缺省时按类型。无标题节点保留子项，失效叶子跳过。目录依次尝试 NCX、HTML、tour、spine。清单记录 fallback，但扫描附加链接处明确未实现替代链 | [CoverManager](https://github.com/kovidgoyal/calibre/blob/b65e4e8ac81bca5d5fac9befa5c407e8f673ce38/src/calibre/ebooks/oeb/transforms/cover.py#L159-L192) 默认生成 XHTML 内嵌 SVG image，可改用 img。尺寸读取失败取 600 × 800，封面页移到 spine 首位 |

- **目录**。Hebi 依包版本选择 NCX 或 NAV。缺少有效的 EPUB 2 toc 声明时不按媒体类型猜测，以免选错目录。目录已明确时，[兼容模式](compatibility.md#epub-目录和局部故障)可跳过失效的包内目标并上提可用子项，全部失效时按线性 spine 补列。这样既保留真实小节，又能访问无目录入口的页面。越界路径、取消和完整性错误仍终止操作。
- **资源**。[章节挂载](../src/epub/chapter.rs)只沿作者声明的替代链尝试，至多检查八项，并检测环路。可省略资源缺失时保留可读文字。若只剩损坏图片，不能用同目录下的其他图片替代，更不能把空白页确认成阅读进度。
- **封面**。直接显示 [SVG 包装的图片和纯图章节](epub-images.md)，保留原 spine 顺序。书库封面候选、转换器生成页和原书阅读位置用途不同。用首张插图修补失效 NCX，或插入一张新封面，都会使原有导航与定位失去对应关系。

## 离线复验

先按 [Web 宿主说明](web-host.md#浏览器复验)准备 Chromium、Playwright Core、Node.js 和 Rust WASM 目标。在仓库根目录执行。第一组只依赖仓库内容，生成器可单独为其他宿主输出三份公开合成书。

```sh
cargo build --locked --offline --release --target wasm32-unknown-unknown --target-dir target --example web_reader
python3 -B scripts/epub_samples.py target/epub-controls
python3 -B scripts/verify_epub_upstream.py
```

完整公开复验还需把上述固定版本的 `epubcheck/src/test/resources/epub2/files/epub/` 和 `calibre/resources/quick_start/eng.epub` 放在 `knowledge/data_room/raw/epub/` 下。保留原始换行和许可。目录样例按[固定打包规则](../scripts/compat_inputs.py)生成，已有 EPUB 原样读取。[检查脚本](../scripts/verify_epub_upstream.py)核对公开输入的 SHA-256 前 16 位，缺失、摘要漂移或断言失败时退出非零。

```sh
python3 -B scripts/verify_epub_upstream.py --external
python3 -B scripts/verify_compat.py --browser > target/compat-browser.json
```

第二条另测[既有异常与正常文件](compatibility.md#replay)。独立构建的 24 份合成输入通过 48 组双模式检查和 24 组默认浏览器检查，该命令未包含原清单另列的 7 份外部文件。

仅在获准的本地环境中，把 `HEBI_EPUB_LOCAL` 指向原始软件设计类 EPUB 2，单独执行 `python3 -B scripts/verify_epub_upstream.py --local`。它按原始 OPF、NCX 独立核对 32 项、157 个节点和首项文件缺失，再验证兼容模式的 156 个跳转。只报告状态、阶段、版本与计数，失败时可附驱动脚本行号。浏览器使用临时档案。原件、路径、正文、截图、摘要和阅读记录均不入库。
