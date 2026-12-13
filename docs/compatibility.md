# 解析模式与兼容性回归

同一份文件在打开时选定解析模式。日常阅读默认使用 `Mode::Compatible`，核对文件问题时可用 `Mode::Strict`。两者沿用相同的[格式限制](architecture-reference.md)、取消令牌、修订身份和授权检查。兼容模式在解析现场识别下表两种情况，不会在读取失败后重新打开文件。

| 输入 | 严格模式 | 兼容模式 |
| --- | --- | --- |
| EPUB 3 包版本 `3.0` 两侧有 XML 空白 | 拒绝 | 去掉两侧空白后按 3.0 解析，保留原始 OPF 字节 |
| PDF 最后一个 `%%EOF` 后夹有单个 NUL，除此以外仅有 ASCII 空白 | 拒绝 | 忽略这个字节，仍从同一处读取 `startxref` 并验证修订链 |
| 合法的 PDF 1.7、2.0 结构，包括偏移文件头、增量修订 | 沿原路径解析 | 沿原路径解析 |
| EPUB 静态章节缺少可省略的图片 | 保留可读正文，报告降级 | 同左 |
| CRC 失败、超限、取消、访问被拒或源失效 | 停止该操作 | 同左 |

两种模式都不推断写回资格。阅读进度和高亮仍写入 [sidecar](sidecar.md)。打开时计算的 SHA-256 包含原始空白和尾部字节。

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
- 位置使用固定标记、从零起算的 spine 出现序号、阅读顺序索引、页索引或 PDF 对象号与生成号。`asset` 中的 `index` 对应该章 `Chapter.missing` 的有序条目。记录不复制正文、路径、媒体类型字符串或口令。
- 每个收集器最多保留 32 条定长记录。超出后 `truncated` 为真，最新拒绝可替换末条。Web 阅读器的 `open` 命令接受 `mode` 为 `strict` 或 `compatible`，省略时默认兼容。`open`、`render` 及解析失败的应答携带累计 `diagnostics`。

<a id="replay"></a>

## 离线复验

在仓库根目录使用 Rust 1.100.1、Python 3.10+ 和 Node.js 24。提前缓存 Cargo 依赖和 WASM 目标。以下前两条测试命令仅依赖仓库内的输入。报告写入 `target/`，复跑时可另取文件名保留旧结果。

```sh
cargo build --offline --locked --release --target wasm32-unknown-unknown --target-dir target --example web_reader
cargo test --offline --locked --test compat --test epub --test reading
python3 -B scripts/verify_compat.py > target/compat.json
```

[独立清单](../scripts/compat.json)按标准、历史、异常和公开实际文件分组，列出来源、许可、版本、输入摘要和两种模式的预期。合成输入由[生成脚本](../scripts/compat_inputs.py)在内存中构造。Linux CI 运行 17 个合成输入，另外 7 个外部输入在两种模式下分别标为未执行。

完整复验按清单的 `sources` 固定提交，在 `knowledge/data_room/raw/` 下按 `path` 放置对应的 EPUBCheck、W3C 和 PDF Association 公开文件或目录。保留上游文件字节、换行和许可。EPUB 目录按固定顺序、时间和压缩方法打包。摘要不符先核对输入和 zlib 版本。缺少指定文件或摘要漂移会终止完整复验。私人书籍留在获准的本地环境，提交公开的最小复现即可。

```sh
python3 -B scripts/verify_compat.py --external > target/compat-full.json
python3 -B scripts/verify_compat.py --external --browser > target/compat-browser.json
```

[WASM 探针](../scripts/compat.mjs)逐例创建新实例，核对修订摘要、首次失败或成功阶段、完整诊断和章节资源数或非空白像素缓冲。结果分为正常、恢复、降级、预期拒绝、意外失败和未执行。应答偏离预期时进程返回非零。预期拒绝只说明限制仍可复现。

`--browser` 还需提前准备 [Playwright Core 和 Chromium](web-host.md#浏览器复验)。[浏览器检查](../scripts/compat_browser.mjs)通过文件选择器使用默认模式，单列首章 DOM 文字、图片解码、Canvas 非空白和界面提示的检查结果。WASM 返回 XHTML 只证明生成了章节。完整的翻页、重排、锚点和重开仍按 [M1 清单](m1-fixtures.md)复验。

## 2026-12-13 实测记录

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
