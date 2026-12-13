# 解析模式与兼容性回归

同一份文件在打开时选定解析模式。日常阅读默认使用 `Mode::Compatible`，核对文件问题时可用 `Mode::Strict`。两者沿用相同的[格式限制](architecture-reference.md)、取消令牌、修订身份和授权检查。兼容模式在解析现场识别下表中的例外，不会在读取失败后重新打开文件。

| 输入 | 严格模式 | 兼容模式 |
| --- | --- | --- |
| OPF 版本 `2.0`，含有效的 `spine@toc` 和 NCX | 正常读取 | 同左 |
| 普通 Deflate 文件的标志为 `0x0816` | 拒绝 | 按需完整解码并校验成员 |
| 空目录的 Deflate 标志为 `0x0816` | 拒绝 | 打开时[核对两处头和完整的空块](epub-hosts.md)，不把目录当作资源 |
| Stored 的 `mimetype` 标志为 `0x0816` | 拒绝 | 校验首项布局、长度、CRC 和固定内容 |
| EPUB 3 包版本 `3.0` 两侧有 XML 空白 | 拒绝 | 去掉两侧空白后按 3.0 解析，保留原始 OPF 字节 |
| PDF 最后一个 `%%EOF` 后夹有单个 NUL，除此以外仅有 ASCII 空白 | 拒绝 | 忽略这个字节，仍从同一处读取 `startxref` 并验证修订链 |
| PDF 最终 `startxref` 指向传统表紧前方的单个 LF | 拒绝 | 只对非加密、单节、无补充流的完整传统表尝试前移一字节，不能叠加 NUL 恢复 |
| 最后的指针指回旧交叉引用表或旧流，末节衔接冲突 | 拒绝 | 同左 |
| 合法的 PDF 1.7、2.0 结构，包括偏移文件头、增量修订 | 沿原路径解析 | 沿原路径解析 |
| 已声明的 NCX 或 NAV 有失效包内链接 | 拒绝读取该目录 | 保留可用节点，全部失效时按 spine 列出 |
| 单章缺失或作者替代项形成环路 | 该章报错 | Web 阅读器保留失败章位置，可从目录或相邻章节继续 |
| EPUB 静态章节缺少可省略的图片 | 保留可读正文，报告降级 | 同左 |
| CRC 失败、超限、取消、访问被拒或源失效 | 停止该操作 | 同左 |

两种模式都不推断写回资格。宿主须[另行核对身份、修改权限、修订基线、签名策略和对象归属](pdf-eligibility.md)。阅读进度和高亮仍写入 [sidecar](sidecar.md)。打开时计算的 SHA-256 包含原始空白和尾部字节。

## 宿主接入

每次打开创建一个 [`Diagnostics`](../src/compat.rs)。在已有的 Probe 工作项中使用下列调用。收集器由宿主持有，打开失败后仍可检查。

```rust
use hebi::compat::{Diagnostics, Mode, Options};
use hebi::session::reading::Document;

let log = Diagnostics::default();
let options = Options { mode: Mode::Strict, diagnostics: Some(&log) };
let document = Document::probe_with_options(&budget, &source, options);
let entries = log.entries();
```

原有 `Document::probe` 默认兼容且不收集诊断。直接使用格式接口时，可调用 `Container::open_with_options(source, limits, cancel, options)` 或 `Bootstrap::open_with_options(source, cancel, limits, options)`。载入根、读取目录、挂载章节、取页及准备页面使用打开时的策略。底层单次字节读取及宿主存储错误仍按原接口处理。

- 每条记录含稳定分类 `code`、严重程度 `severity`、阶段 `stage`、位置 `location`、原因 `cause` 和结果 `outcome`。成功且没有例外时列表为空。恢复和局部降级为警告，拒绝为错误。
- `unsupported_version` 表示版本超出范围，`unsupported_feature` 表示缺少能力，`missing_resource` 表示资源缺失，`invalid_document` 与 `integrity_failure` 分别对应结构和完整性错误。结合结果判断是否可以继续阅读。
- 位置使用固定标记、ZIP 成员的本地头偏移与方法和原始标志、从零起算的 spine 出现序号、阅读顺序索引、页索引或 PDF 对象号与生成号。`asset` 中的 `index` 对应该章 `Chapter.missing` 的有序条目，`kind` 区分样式表、字体和图片。记录不复制正文、路径、媒体类型字符串或口令。
- 每个收集器最多保留 32 条定长记录。超出后 `truncated` 为真，最新拒绝可替换末条。Web 阅读器的 `open` 命令接受 `mode` 为 `strict` 或 `compatible`，省略时默认兼容。`open`、`render` 及解析失败的应答携带累计 `diagnostics`。

<a id="replay"></a>

## 离线复验

在仓库根目录使用 Rust 1.100.1、Python 3.10+ 和 Node.js 24。提前缓存 Cargo 依赖和 WASM 目标。以下前两条测试命令仅依赖仓库内的输入。报告写入 `target/`，复跑时可另取文件名保留旧结果。

```sh
cargo build --offline --locked --release --target wasm32-unknown-unknown --target-dir target --example web_reader
cargo test --offline --locked --test compat --test epub --test reading
python3 -B scripts/verify_compat.py > target/compat.json
```

[独立清单](../scripts/compat.json)按标准、历史、异常和公开实际文件分组，列出来源、许可、版本、输入摘要和两种模式的预期。合成输入由[生成脚本](../scripts/compat_inputs.py)在内存中构造。Linux CI 运行 24 个合成输入，另外 7 个外部输入在两种模式下分别标为未执行。

完整复验按清单的 `sources` 固定提交，在 `knowledge/data_room/raw/` 下按 `path` 放置对应的 EPUBCheck、W3C 和 PDF Association 公开文件或目录。保留上游文件字节、换行和许可。EPUB 目录按固定顺序、时间和压缩方法打包。摘要不符先核对输入和 zlib 版本。缺少指定文件或摘要漂移会终止完整复验。私人书籍留在获准的本地环境，提交公开的最小复现即可。

```sh
python3 -B scripts/verify_compat.py --external > target/compat-full.json
python3 -B scripts/verify_compat.py --external --browser > target/compat-browser.json
```

[WASM 探针](../scripts/compat.mjs)逐例创建新实例，核对修订摘要、首次失败或成功阶段、完整诊断和章节资源数或非空白像素缓冲。结果分为正常、恢复、降级、预期拒绝、意外失败和未执行。应答偏离预期时进程返回非零。预期拒绝只说明限制仍可复现。

`--browser` 还需提前准备 [Playwright Core 和 Chromium](web-host.md#浏览器复验)。[浏览器检查](../scripts/compat_browser.mjs)通过文件选择器使用默认模式，单列首章 DOM 文字、图片解码、Canvas 非空白和界面提示的检查结果。WASM 返回 XHTML 只证明生成了章节。双目录对照还核对翻章、片段跳转和重开。完整的重排和锚点回归仍按 [M1 清单](m1-fixtures.md)复验。

## EPUB 目录和局部故障

[PS-278](https://linear.app/kakenhe/issue/PS-278) 保留 `Publication::toc()` 的链接列表。需要解释来源时调用 [`navigation()`](../src/epub/publication/navigation.rs)，检查 `TocSource::Ncx`、`Nav` 或 `Spine`。Web 的 `open` 应答在 `meta.tocSource` 返回对应小写值。

- 两种模式都要求 OPF 已明确指定版本对应的目录，且 spine 有可验证的线性项。兼容模式跳过无标签、无目标、无法匹配 spine 的本地链接，有效子节点上提。若已声明的目录文件缺失、编码冲突、XML 损坏或没有可用项，使用线性阅读顺序和原始 idref 列表。重复项仍可分别进入。禁止的 DTD、歧义目录、外部或越界目标、授权失败、完整性错误、取消和超限不触发替代读取。
- 按[静态章节规则](epub-static.md)查找作者提供的替代项。缺少可选样式、字体或图片时保留文字。兼容模式下，无法显示的章节只返回 `unavailable` 和诊断，阅读器显示位置、原因和导航按钮。找不到片段时由读者选择是否回到章首。失败帧不能确认、保存进度或接收高亮，重开仍定位到上一次已确认的内容。
- [合成样例](../scripts/compat_inputs.py) `isolated-chapters` 的 SHA-256 前 12 位为 `5235393a8709`。失效封面后是循环回退章、失效片段及有效子项。按上方命令加 `--browser`，核对两个模式的不同结果，再实测从失败位置打开目录、继续、关闭和重开。最近一次成功显示第 3 项后退到失败的第 2 项，重开应仍在第 3 项。`cargo test --locked --test epub isolation` 另测嵌套层级、取消和资源用途。

PS-278 独立分支在 Git `42b3a54` 基础上构建。Linux x86-64、Rust 1.100.1、Node.js 24.22.2、Chromium 156.0.8078.4，公开读取权限，release WASM 摘要前缀 `d78786982105`。加入 `isolated-chapters` 后，30 份文件的 60 组双模式检查和 30 组默认模式浏览器检查符合预期。EPUBCheck 的 `ncx-missing` 在严格模式拒绝，兼容模式保留正文和可用目录。此处未计入后续合并的[图像章](epub-images.md)和[旧版编码](epub-legacy.md)用例。未运行 iOS、Windows、私人样书或 EPUBCheck 校验程序。

<a id="zip-ncx"></a>

## 2026-12-13 的 EPUB 2 导航与 ZIP 标志复验

[PS-273](https://linear.app/kakenhe/issue/PS-273) 和 [PS-274](https://linear.app/kakenhe/issue/PS-274) 基于 `a0d69cc` 的工作区构建。使用 Linux x86-64、Rust 1.100.1、Python 3.14.10、zlib 1.3.2、Node.js 24.22.2、Chromium Headless Shell 156.0.8078.4。输入均为公开本地文件，权限为 `public`。WASM 探针视口 800 × 600，DPR 1，缩放 1，旋转 0°。release WASM 的 SHA-256 为 `7dcd488bdb0d8bd915dec97e4379d45f1270becc28bd5407354be8d0826c7e92`，M1 Web 资产摘要前缀为 `0a6000717d2948c2`。

按[离线复验](#replay)构建。22 个合成输入共 44 组，全部符合预期。另加 7 个固定外部输入后，双模式共 58 组。双目录用例在两种模式都检查章节数、目录顺序、标签、层级、目标索引与片段。ZIP 诊断含成员偏移、方法和十进制原始标志，`2070` 对应 `0x0816`。

| WASM 完整清单 | 正常 | 恢复 | 局部降级 | 预期拒绝 | 意外失败 | 未执行 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 严格 | 13 | 0 | 1 | 15 | 0 | 0 |
| 兼容 | 13 | 6 | 1 | 9 | 0 | 0 |

### 导航与阅读顺序

- EPUBCheck 的 `epub2-minimal`（`e76e6fc329d5`）和 `epub2-ncx`（`5cd161e97787`）在两种模式均能生成首章，没有恢复诊断。`ncx-missing` 在导航阶段拒绝，单改版本号的 `v2-attr` 因缺少 NCX 声明在加载 OPF 时拒绝。W3C 版本 `0` 对照仍不支持。
- 合成的 `dual-epub2`（`77fb558f4b1a`）和 `dual-epub3`（`5bc9faa183c3`）故意同时提供 NCX 和 NAV。前者显示 NCX 的 B、A、A 的子节，后者显示 NAV 的 A、B。两者均按 A、B、A 翻章，跳过夹在其中的非线性项，重复的 A 有独立页位。两次重开分别检查第三个线性出现项、第一章的 `#s2` 小节。浏览器还核对小节在视口内和当前目录按钮。
- [Rust 用例](../tests/epub/epub2.rs)覆盖三层 NCX、相对路径、百分号解码、空锚、重复资源的 CFI、按需读取 guide 和拒绝越界目标、未知 DTD 及内部子集。Web 只列出线性章节及对应目录项。核心保留非线性出现项和 guide 引用。

### ZIP 对照

下表列出输入 SHA-256 前缀，完整摘要见[清单](../scripts/compat.json)。同一版本的两个 Deflate 组只改本地头和中央目录中的同一位。Stored 组仅改首个 `mimetype` 的两处标志。Python `zipfile` 的 `testzip()` 也通过这六例。

| 方法和标志 | EPUB 2 | EPUB 3 | 严格 | 兼容 |
| --- | --- | --- | --- | --- |
| Deflate `0x0806` | `a6b3893090d9` | `e2441da896f2` | 正常 | 正常 |
| Deflate `0x0816` | `1f7e193aaf91` | `cc9f9adccebf` | 第 4 位为预留位，`epub_deflate_flags` | 对普通文件执行完整 Deflate 解码与校验 |
| Stored `mimetype` 的 `0x0816` | `aad205fa1f31` | `8738cfe5f9dd` | 第 1、2 位对 Stored 未定义，且第 4 位为预留位，`epub_stored_flags` | 仅接受首项、无额外字段、20 字节原文精确匹配并通过校验 |

严格模式在 `probe` 阶段拒绝这两种异常。兼容模式逐成员延迟验证，本地头与中央目录须原值相同，成功后只记一次 `member` 恢复。失败时不交付该成员。[拒绝测试](../tests/epub/flags.rs)覆盖加密、其他未知位、未知方法、两处头不一致、流截断和多余字节、伪造长度、CRC 失败、越界、重名、异常膨胀、取消和错误的媒体类型字面值。

### 其他复验与边界

在上述构建和外部样本就绪后运行以下命令。

```sh
cargo fmt --all -- --check
cargo clippy --offline --locked --all-targets -- -D warnings
CARGO_NET_OFFLINE=true python3 -B scripts/verify_m0.py
python3 -B scripts/test_verify_m1.py
python3 -B scripts/verify_m1.py --host web --driver node examples/web/reading.mjs
python3 -B scripts/verify_m1.py --external --host web --driver node examples/web/reading.mjs
node examples/web/races.mjs
cargo test --offline --locked --manifest-path hosts/ios/Cargo.toml
```

- 默认 Chromium 模式下 20 例显示首章或页面，9 例按预期拒绝。M1 的 2 个自带对照、4 本 EPUB、5 份 PDF 以及双标签页保存竞态均通过。
- 根包 236 项测试通过，零跳过，含 M0 的 7+7 结构回归、ZIP64 和数据描述符。M1 校验脚本 9 项、Linux 上的 iOS Rust 适配器 5 项通过。
- 本轮未运行 iOS 模拟器、Windows WebView2、墨水屏实机、第三方阅读器或 EPUBCheck 程序，未使用私有书籍或复测大文件性能。原生宿主的目录界面未改动。非 UTF-8 章节、任意 DTD、纯图片章节和目录坏链接的局部恢复仍不在本次验证范围内。

## 2026-12-13 的初始解析策略与回归库记录

本次范围为 [PS-270 解析策略与诊断](https://linear.app/kakenhe/issue/PS-270) 和 [PS-271 兼容性回归库](https://linear.app/kakenhe/issue/PS-271)。在不含 `knowledge` 的干净副本中，34 组离线检查均符合预期。单独改错 `text` 的严格模式资源数预期后，仅这一项报告意外失败，进程返回 1。

[改动前的 24 项实测](../scripts/compat-before.json)来自 `025c9ec` 的默认 Web 阅读器。知识库 `expansion-02` 的 12 组输入摘要、阶段和结果均与归档一致。上游预期单列在 `upstreamExpectations`，本轮没有运行 EPUBCheck、Readium 或 calibre。

本次基于 `025c9ec` 的工作区构建使用 Linux x86-64、Rust 1.100.1、Python 3.14.10、zlib 1.3.2、Node.js 24.22.2。公开本地文件，WASM 视口 800 × 600，DPR 和缩放均为 1，旋转 0°。release WASM 的 SHA-256 为 `441e01db32747d5eb32539d6a04cf44d2e7d48397ef80c5ab25fbae14713597f`。

| WASM 完整清单 | 正常 | 恢复 | 局部降级 | 预期拒绝 | 意外失败 | 未执行 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 严格 | 8 | 0 | 1 | 15 | 0 | 0 |
| 兼容 | 8 | 2 | 1 | 13 | 0 | 0 |

- 相比改动前，兼容模式新增两条恢复路径。两种模式都明确拒绝合成的 PDF 9.9，旧版曾输出像素。缺图时保留正文并给出诊断。
- 合规 EPUB 2 最小包、NCX 正反例和 W3C 版本 0 对照均在版本检查时停止，尚未执行 NCX 解析。Deflate 的 `0x0806` 对照能生成章节，单独增加 `0x0010` 后被拒绝。失效目录、内嵌 SVG 和无文本图片章节仍受限。
- Chromium Headless Shell 156.0.8078.4 默认模式下，11 例显示首章或页面，13 例按预期拒绝。另按[原有 Web 流程](web-host.md#浏览器复验)通过 2 个自带对照、4 本 EPUB 和 5 份 PDF，[双标签页保存竞态](sidecar.md#web-翻页与保存竞态回放)通过。Web 资产摘要前缀为 `1f2a5ca66244c3ee`。
- `python3 -B scripts/verify_m0.py` 通过原 7+7 结构回归及根包 229 项测试，零跳过。`cargo test --offline --locked --manifest-path hosts/ios/Cargo.toml` 在 Linux 通过 5 项适配器测试。未运行 iOS 模拟器、Windows WebView2 和墨水屏实机，未复验大文件性能。M0、M1 的清单和计数保持独立。
