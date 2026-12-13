# PDF 1.7 与 2.0 的修订链和异常恢复

[PS-272](https://linear.app/kakenhe/issue/PS-272) 为 [PS-277](https://linear.app/kakenhe/issue/PS-277) 提供依据。**建议 M2.1 只新增一种修复**，在兼容模式下允许最后的 `startxref` 指向传统表前紧邻的一个换行。先检查最后一节与文件尾是否衔接。四个实现都能在 `stale` 样例上无警告地读出旧页，成功出图不能证明修订完整。本次仅增加研究工具和对照记录，未更改解析器或授权。

当前实现和写回资格见[PS-277 原生复验](pdf-eligibility.md)。下表的旧版误读和拒绝结果保留为实施前基线。

## 已有路径

[PDF 1.7](https://pdfa.org/resource/iso-32000-1/) 和 [PDF 2.0](https://pdfa.org/resource/iso-32000-2/) 的 §7.5.4–7.5.8 涵盖表、文件尾、增量更新、对象流和交叉引用流。[PDF 2.0 勘误](https://pdf-issues.pdfa.org/32000-2-2020/clause07.html) 还明确了最后一节的偏移、`Prev` 和混合引用的 `XRefStm`。下列结构本身均走 Hebi 的常规读取路径。合成输入只验证列出的结构，未做全文件合规认证。

| 结构 | Hebi 的读取方式与验证点 |
| --- | --- |
| 传统表与文件尾 | [Bootstrap](../src/pdf.rs) 在前 1024 字节定位版本头，在最后 4096 字节核对末尾标记并读取最后的 `startxref`。按文件头基址加逻辑偏移，检查溢出与越界。表内保留生成号及空闲条目。 |
| 文件头前缀 | 两种模式均已支持。[现有测试](../tests/pdf.rs) 中 PDF Association 的偏移样例以 656 为基址，逻辑 4248 对应物理 4904。下文的合成 `offset20` 用同一基址，逻辑 262 对应物理 918。 |
| 交叉引用流、对象流 | [流读取](../src/pdf/stream.rs) 核对 `W`、`Index`、`Size`、解码尺寸和条目数。类型 2 的条目给出对象流号和下标。取对象时再检查对象流的代号、`N`、`First`、对象号和索引。 |
| 增量更新 | 沿 `Prev` 由新到旧合并，新条目和释放记录遮住旧条目。检测重复偏移，按访问过的所有节累计条目数。页树按需取对象，打开成功仍可能在[取页](../src/pdf/pages.rs)时失败。 |
| 混合引用 | 传统表的 `XRefStm` 指向同次修订的补充流。Hebi 在同节用流覆盖表项，按主表的 `Prev` 继续。这里只实测互补条目，冲突时的优先级见源码和 Rust 单测。 |

已有例外是最后的 `%%EOF` 后多一个 NUL，其余仅有 ASCII 空白。兼容模式核对修订链后记录 `pdf_trailing_nul`，严格模式拒绝。原字节和摘要保持不变。详见[双模式约定](compatibility.md)。

## 2026-12-13 实测

在 Linux x86-64 的 LayerFS 沙箱里，基于 Hebi `42b3a54` 构建 Web 阅读器，Rust 1.100.1、Python 3.11.2、Node.js 24.22.2。release WASM 的 SHA-256 为 `63a8e7d7957f5db87ab3e40aec5e25a8fb8aa81f8b06f89195528eb264524e83`。输入均为本地合成的公开、未加密、未签名文档。四个读取器在内存中读相同字节，不写文件。

- **Hebi** 执行了 15 例 × 两种模式。视口 800 × 600，DPR 和缩放均为 1，旋转 0°。成功项由 [WASM 探针](../scripts/compat.mjs) 核对修订摘要和非空白像素，表内数字是首页对象号。两模式结果相同的只写一次。失败项给出诊断原因，默认位置是 `probe / pdf_xref`，错误码为 `invalid_document`。
- **参考实现** 各执行 15 例，只验证取首页及其可见宽度，单位为点。MuPDF 的“修”表示 `is_repaired` 为真，PDFium 的“重”表示 `FPDF_DocumentHasValidCrossReferenceTable` 为假，PDF.js 的“扫”表示记录到全对象索引警告。未标注的行只说明未见相应信号。三个信号含义各异，不能用作编辑许可。
- 增量样例把页树的唯一子页从对象 3 改成对象 5，宽度从 80 改到 120。`hybrid17` 另把 `CropBox` 放进对象流，将可见宽度裁到 70。Hebi 的探针只报告页号和出图结果，没有测量裁剪宽度。

| ID 与 SHA-256 前 12 位 | 构造或变动 | Hebi | MuPDF | PDFium | PDF.js |
| --- | --- | --- | --- | --- | --- |
| table17 `94d2c097eda2` | 1.7，传统表 | 3 | 80 | 80 | 80 |
| table20 `a6ecbfaded6f` | 2.0，传统表 | 3 | 80 | 80 | 80 |
| offset20 `56f69e8f292c` | 表前的文件头整体后移 656 字节 | 3 | 80，前缀警告 | 80 | 80 |
| stream20 `064dd6a3b69f` | 交叉引用流指向含页字典的对象流 | 3 | 80 | 80 | 80 |
| update17 `5cea4b4a62c4` | 追加新页和第二节表 | 5 | 120 | 120 | 120 |
| hybrid17 `2a5124b6ce1b` | 增量表和补充流 | 5 | 70 | 70 | 70 |
| nul `cb287562762c` | 末尾多一个 NUL | 严格拒绝，兼容恢复 3，均在 `probe / pdf_trailer` | 80 | 80 | 80 |
| early `3f5427bfdc29` | 1.7，偏移 262 改为 261，落在 LF | 拒绝 `invalid_structure` | 80 | 80 | 80 |
| early20 `45120bc7f207` | 2.0，同样提前一个字节 | 拒绝 `invalid_structure` | 80 | 80 | 80 |
| late `ff7fd3111b89` | 1.7，偏移改为 263，落在字母 r | 拒绝 `invalid_structure` | 80，修 | 80，重 | 80，扫 |
| bad-row `7c50241d0fd7` | 将对象 1 的表项类型从 n 改成 ? | 拒绝 `invalid_structure` | 80，修 | 80 | 80，扫 |
| bad-index20 `066d5f5a88ec` | 对象流仅有一项，索引从 0 改成 1 | `page` 阶段第 0 页拒绝 `bounds` | 80 | 表标记有效，取页失败 | 扫，取页失败 |
| bad-prev `2356c61f9e20` | 第二节的 `Prev` 越界到 999999 | 拒绝 `bounds` | 120，修 | 120，重 | 120，扫 |
| cycle `d5dccac73571` | `Prev` 指向第二节自身 567 | 拒绝 `cycle` | 报递归和缺根，零页 | 120，重 | 跳过重复节后扫，120 |
| stale `6ba3ef20f650` | 最终 `startxref` 从 567 改回有效旧表 262 | **3，旧版** | **80，旧版** | **80，旧版** | **80，旧版** |

严格模式 7 例出图、8 例拒绝。兼容模式 8 例出图（含 1 例恢复）、7 例拒绝。两组出图都包含 1 次旧版误读。未执行浏览器 UI、iOS、Windows、参考实现像素对比、签名验证、权限变更、原件写回、大文件或性能测试。

## 对照源码（静态观察）

以下定位解释实测差异。未给参考实现插桩，源码分支与实测信号分别记录。

- **MuPDF 1.26.10**，PyMuPDF 1.26.5。[`pdf_read_start_xref`](https://github.com/ArtifexSoftware/mupdf/blob/1.26.10/source/pdf/pdf-xref.c#L875-L944) 取末尾 1024 字节，[`pdf_read_xref`](https://github.com/ArtifexSoftware/mupdf/blob/1.26.10/source/pdf/pdf-xref.c#L1433-L1534) 加头偏移后跳过空白，分派表或流，读取补充流后沿主节追溯，碰到重复偏移警告并停止。只截断链可能缺少旧节中的根，见 `cycle`。[加载失败](https://github.com/ArtifexSoftware/mupdf/blob/1.26.10/source/pdf/pdf-xref.c#L1794-L1815)时会区分系统错误和稍后再试，其余可进入[从头重建](https://github.com/ArtifexSoftware/mupdf/blob/1.26.10/source/pdf/pdf-repair.c#L381-L465)。[`pdf_load_obj_stm`](https://github.com/ArtifexSoftware/mupdf/blob/1.26.10/source/pdf/pdf-xref.c#L1980-L2021) 枚举流内对象号并比对所属流，解释了错误下标仍可取页的现象。
- **PDFium 126.0.6462.0**，pypdfium2 4.30.0。源码按 Chromium 6462 的 `7b7c83f` 对照，二进制只报告版本。[入口](https://github.com/chromium/pdfium/blob/7b7c83fba6d0af8d8847ee606569c35880512995/core/fpdfapi/parser/cpdf_parser.cpp#L227-L300) 反查 4096 字节，偏移失效、表流加载失败或根异常时可[重建索引](https://github.com/chromium/pdfium/blob/7b7c83fba6d0af8d8847ee606569c35880512995/core/fpdfapi/parser/cpdf_parser.cpp#L665-L737)。[收集修订](https://github.com/chromium/pdfium/blob/7b7c83fba6d0af8d8847ee606569c35880512995/core/fpdfapi/parser/cpdf_parser.cpp#L616-L663)时拒绝环，[增量节先载流再载表](https://github.com/chromium/pdfium/blob/7b7c83fba6d0af8d8847ee606569c35880512995/core/fpdfapi/parser/cpdf_parser.cpp#L347-L414)。[表项代码](https://github.com/chromium/pdfium/blob/7b7c83fba6d0af8d8847ee606569c35880512995/core/fpdfapi/parser/cpdf_parser.cpp#L518-L542) 将非 f 类型按普通项处理，而[取压缩对象](https://github.com/chromium/pdfium/blob/7b7c83fba6d0af8d8847ee606569c35880512995/core/fpdfapi/parser/cpdf_object_stream.cpp#L66-L81)检查下标与对象号。因此[表有效标记](https://github.com/chromium/pdfium/blob/7b7c83fba6d0af8d8847ee606569c35880512995/core/fpdfapi/parser/cpdf_document.cpp#L305-L309)不能证明所有项可靠。
- **PDF.js 4.10.38**，构建 `f9bea397f`。[非线性文件](https://github.com/mozilla/pdf.js/blob/v4.10.38/src/core/document.js#L915-L993)按 1024 字节窗口向前找末尾指针。[队列](https://github.com/mozilla/pdf.js/blob/v4.10.38/src/core/xref.js#L666-L750)按表、流分别处理，纳入 `XRefStm` 和 `Prev`，跳过重复偏移。发生 `XRefParseException` 时，[工作线程](https://github.com/mozilla/pdf.js/blob/v4.10.38/src/core/worker.js#L326-L341)请求全流，进入[`indexObjects`](https://github.com/mozilla/pdf.js/blob/v4.10.38/src/core/xref.js#L384-L565)。这会增加整文件读取与内存成本，也无法保证[压缩对象下标](https://github.com/mozilla/pdf.js/blob/v4.10.38/src/core/xref.js#L877-L948)可用。

## 给 PS-277 的决策

以下预算是建议值。所有恢复只限兼容模式，严格模式保留错误。准入前核对同一不可变源、读取许可和取消状态。预算耗尽、读取失败、权限拒绝、源变更或取消立即结束，不能触发额外扫描。复用[默认上限](../src/pdf.rs)或调用方更紧的限制，最多 64 次修订、累计 250000 条记录、单节 4 MiB、每次流或页面解码 16 MiB。失败尝试也计费，禁止重置预算重试。

| 情形与取舍 | 条件、额外预算与成功判据 | 拒绝边界 |
| --- | --- | --- |
| 优先检查末节衔接 | 在现有尾部和末节窗口内核对实际解析出的节结束位置，到最后一个 `startxref` 之间只允许 PDF 空白。先限定非线性传统表，不额外找旧尾。 | 像 `stale` 这样中间还有旧尾或另一节，判为修订冲突。拒绝当前修订，禁止静默回到旧页。线性化或窗口不足时不靠此检查推断可信。 |
| 新增 `early`、`early20` | 只处理单节传统表。已读窗口首字节恰为 LF，紧随完整、独立的 `xref`。只前移读取游标 1 字节，零额外扫描、一次解析。核对节尾衔接、`Size`、根、条目和代号，按需核对所读对象身份。记录声明与实际逻辑偏移、恢复原因和只读状态。 | 非 LF、多个空白、流、`Prev`、混合引用、加密、更多损坏或其他候选均拒绝。取页失败不得交付该页。 |
| 保留 `nul` | 只用现有尾部窗口，单个尾随 NUL 且修订链通过后报告恢复。 | 多个 NUL、截断、其余尾随数据或需要叠加另一修复均拒绝。 |
| 暂缓 `late`、坏表和错误对象索引 | 额外扫描预算为零。维持原校验，定位或归属不确定时没有可接受的成功结果。 | 禁止猜测回退字节数、把未知类型当在用条目、在对象流里另找同号对象。 |
| 暂缓断链、回环、冲突修订和全文件重建 | 只接受既有链可验证的对象，游标和条目受原上限约束。没有第二次索引预算。 | 断链或回环直接拒绝。禁止按物理出现顺序覆盖、补根或复活已释放对象。 |

所有恢复结果一律禁止原件写回。对常规打开也要独立核对操作权限、文件身份与全字节摘要、末次修订基线、对象归属和签名策略。任一项未知或冲突都拒绝写回并给出原因。仅在获许可且修订身份明确时使用隔离的 [sidecar](sidecar.md)，不跨修订迁移批注。实际原件写入留给 M2.3。

## 复验

在仓库根目录运行。先准备锁定的 Rust 依赖和 WASM 标准库。默认命令只测 Hebi，完整参考对照需另外安装三种工具，安装后可离线重跑。

```sh
cargo build --offline --locked --release --target wasm32-unknown-unknown --target-dir target --example web_reader
python3 -B scripts/pdf_recovery.py > target/pdf-hebi.json
cargo test --offline --locked --test pdf --test pages --test compat

python3 -m pip install --target target/pdf-tools PyMuPDF==1.26.5 pypdfium2==4.30.0
npm install --prefix target/pdf-tools --no-save --ignore-scripts --no-audit --no-fund pdfjs-dist@4.10.38
PYTHONPATH=target/pdf-tools python3 -B scripts/pdf_recovery.py \
  --pdfjs target/pdf-tools/node_modules/pdfjs-dist/legacy/build/pdf.mjs > target/pdf-readers.json
```

[生成器](../scripts/pdf_recovery.py)和 [PDF.js 探针](../scripts/pdf_recovery.mjs)输出原始观察值。核对 `sha256` 的完整输入摘要、`hebi` 的 30 条应答与 `references.results` 的 15 组记录。拒绝和旧版误读都记录在报告里，脚本退出成功只表示采集完成。要单独取出一例，使用下列命令。

```sh
PYTHONPATH=scripts python3 -B -c 'from pdf_recovery import cases; import sys; sys.stdout.buffer.write(cases()["stale"])' > target/stale.pdf
```
