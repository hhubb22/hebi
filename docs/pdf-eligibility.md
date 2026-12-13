# PDF 有限恢复和原件批注写回资格

[PS-277](https://linear.app/kakenhe/issue/PS-277) 落实了[对照研究](pdf-recovery.md)的单字节恢复和末节衔接检查。打开、取页、资格检查均只读。实际增量写入留给 M2.3。

## 读取结果与证据

[Bootstrap](../src/pdf.rs) 将原始 `declared_startxref()` 与实际 `revisions()` 分开保留。后者是从新到旧的逻辑偏移，和 `revision_sources()` 一一对应，分别标记传统表、交叉引用流、混合表及补充流偏移。用 `physical()` 加上文件头基址。两种模式都按这个顺序合并修订，保留释放记录。即使宿主未提供诊断收集器，`recovery()` 也保留处理结果。

| 观察 | 严格模式 | 兼容模式 |
| --- | --- | --- |
| 合法表、流、对象流、偏移文件头、增量和混合引用 | 常规读取 | 常规读取 |
| 最终指针越过新节，落在旧表或旧流上 | 拒绝，`revision_conflict` | 同左 |
| 最终指针恰好指向传统表紧前方的 LF | 拒绝，`pdf_early_startxref` | 条件全部通过才报告恢复 |
| 尾部仅多一个 NUL，其余为 ASCII 空白 | 拒绝，`pdf_trailing_nul` | 核对修订链后报告恢复 |
| 坏条目、越界、回环或压缩对象下标错误 | 在打开或取用时拒绝 | 同左，不搜索其他版本 |

表用已解析的 trailer 字典结束位置，流按 `Length` 验证 `endstream`、`endobj` 后取结束位置。到末尾 `startxref` 之间常规路径只接受 PDF 空白和已换行结束的注释。线性化文件开头的字典和文件长度相符、首节的 `Prev` 前指向主节时，核对主节与文件尾的衔接。窗口不足就拒绝。这个检查能阻止 `stale` 回到旧页，不证明任意历史修订均完整无误。

LF 恢复只在已读窗口内前进一字节，后面必须是独立的 `xref`。只接受无加密、无 `Prev`、无补充流的单节传统表，末节和最终指针间只允许 PDF 空白。校验 `Size`、完整条目、对象 0、根引用和代号，直接对象位置必须互异且在表前。读取各对象时再核对对象号和代号，失败时不交付该对象或页面。两种恢复不能叠加。

沿用打开时的预算，默认最多 64 节、累计 250000 条记录、每个节窗口 4 MiB、每次流或页面解码 16 MiB。读取来自同一个固定快照，宿主负责在提交读取任务前核准访问。取消、访问失败、短读、源变更、预算耗尽均终止本次操作。无需重新打开、全文件重建或扫描其他候选偏移。合成单节输入在两种模式下均只读头、尾和节窗口各一次。

## M2.3 接入

调用 [`Bootstrap::check_writeback`](../src/pdf/eligibility.rs)。没有原件更改凭据时传 `None`，不触发额外 I/O。准备对一页批注做原件更新时传入 `Some(WritebackRequest)`，结果是 `Ok(())` 或第一个 `WritebackDenied` 原因。以下均为必要条件。

1. 恢复过的输入返回 `recovered`，加密输入返回 `encrypted`。即使 Standard R6 已解锁也不授予修改权。
2. 宿主把打开实例、固定快照及租约绑定，并在同一队列处理撤权。就绪会话和有效租约须同时允许 `Read`、`Annotate` 和 `ModifyOriginal`，否则返回 `permission`。用实时单调时钟在审计前和返回成功前复核。
3. 编辑时保存 `baseline`、`opening_instance`、末次逻辑 `startxref`、页序号和页对象引用。宿主在存储锁内独立取得原件现在的 `current`，不能直接沿用编辑时的值。文档 ID 必须非空且相等，否则返回 `identity`。两份稳定修订必须是相同的 `sha256:` 加全部原始字节的十六进制摘要。临时身份、仅有存储版本、末次偏移或摘要不符均返回 `revision`。
4. 宿主须对同一份字节给出可信的 `VerifiedUnsigned` 结论。未知或已签名一律返回 `signature`。即使宿主报告未签名，普通对象字典里的 `AcroForm`、`Perms`、`ByteRange`、签名字段和签名类型也会阻止写回。这里保守地拦截表单，不做证书或密码学签名验证。
5. 首版仅对完整的单节传统表做肯定判断。流、增量或混合引用仍可正常读取，写回返回 `unverified_revision`。显式申请时才在一个节窗口的字节上限内读取完整快照，重新计算摘要，按位置逐一核对对象边界、代号和流长度，再从页树核对目标页。无法验证对象或间接流长度返回 `object`。取消、超限与 I/O 失败分别返回 `cancelled`、`limit` 和 `read`。

此结论只对当次核验有效。M2.3 发布时必须重新核准并确保原件没有变化。拒绝写回不会自动授权保存 [sidecar](sidecar.md)。独立验证用户、快照和存储域，批注需要 `Annotate`，受保护原文还需要 `Copy` 和隔离加密存储。未经重新定位，禁止把旧修订的批注应用到新版本。

## Web 阅读器复验

在仓库根目录运行以下两条命令。加上 `--check` 后，[脚本](../scripts/pdf_recovery.py)会核对每次取页或拒绝的结果，以及已显示页面的原件摘要、交叉引用偏移、修订来源和写回拒绝原因。省略该参数可采集观察值。

```sh
cargo build --locked --offline --release --target wasm32-unknown-unknown --example web_reader
python3 -B scripts/pdf_recovery.py --check > target/revisions.json
```

2026-12-13 在 Linux x86-64、Rust 1.100.1、Python 3.11.2、Node.js 24.22.2 下复验。release WASM 摘要前缀 `7ff6ee83c26c`。使用[原先 15 个样例及其摘要](pdf-recovery.md)，视口为 800 × 600，缩放与 DPR 均为 1，无旋转。公开、本地、无原件修改凭据。30 组断言通过。

| 输入 | 严格模式 | 兼容模式 | Web 原件写回 |
| --- | --- | --- | --- |
| table17、table20、offset20、stream20 | 页对象 3 | 同左 | `permission` |
| update17、hybrid17 | 最新页对象 5 | 同左 | `permission` |
| early、early20 | 拒绝 | LF 恢复，页对象 3 | `recovered` |
| nul | 拒绝 | 尾随 NUL 恢复，页对象 3 | `recovered` |
| stale | 拒绝旧修订 | 同左 | 不交付 |
| late、bad-row、bad-prev、cycle、bad-index20 | 拒绝，最后一例在取页时拒绝 | 同左 | 不交付 |

渲染成功的应答包含 `declaredStartxref`、`startxref`、`physicalXref`、`revisionSources`、`recovery` 和 `writebackDenied`。Web 传入空授权，未发起额外对象审计。宿主具备授权的判断路径另见下表。

## 原生复验

2026-12-13 在 Linux x86-64 的 LayerFS Docker 沙箱内，以 Git `d20ce5b` 为基线，Rust 1.100.1、Cargo 1.100.1、开发配置、离线锁定依赖，使用合成字节和本地公开样例。[合成测试](../tests/pdf_eligibility.rs) 在兼容模式读取第 0 页，逐例检查操作前后的原始 SHA-256，输出完整摘要。模拟宿主授予三项权限并声明未签名，用于验证即使宿主误报也会拦截下列签名指示。签名样例只合成字典字段。

| 输入与 SHA-256 前 12 位 | 页对象 | 读取诊断 | 原件写回资格 |
| --- | --- | --- | --- |
| standard `94d2c097eda2` | 3 0 | 无 | 通过 |
| comment `bfcb46741fcd` | 3 0 | 无 | 通过 |
| incremental `35f0002e6119` | 3 0 | 无 | `unverified_revision` |
| early `3f5427bfdc29` | 3 0 | `pdf_early_startxref`，261 → 262 | `recovered` |
| nul `cb287562762c` | 3 0 | `pdf_trailing_nul` | `recovered` |
| signed `654d1c6b97c7` | 3 0 | 无 | `signature` |
| form `971b1f8b19f7` | 3 0 | 无 | `signature` |
| signature_object `2c1eecc23add` | 3 0 | 无 | `signature` |
| unvisited_object `c6bb002ab9bf` | 3 0 | 只取页字典成功，未读取内容流 | `object` |

同一 standard 样例缺少批注或修改权限、过期或撤权时返回 `permission`。签名结论未知或已签名时返回 `signature`。更换身份、修订、页代号分别返回 `identity`、`revision`、`object`。被拒的 `stale` 等输入无法取得有效的 Bootstrap，也没有写回资格。合成测试另核对传统表和流的旧节冲突、线性化前指、失败时的读取计数、加密锁定和禁止叠加恢复。

在仓库根目录执行。前两条检查通过，第三条 8 项通过。后两条需要 PDF Association 的 7 份 PDF 和按 [M0 打包规则](../scripts/verify_m0.py)生成的 W3C `pkg-spine-progression_rtl.epub`，分别通过 56、17 项。最后一组覆盖 sidecar 的权限与真实文件摘要，偏移样例摘要前缀为 `a5b92313770f`。

```sh
cargo fmt --all -- --check
cargo clippy --offline --locked --lib --test pdf_eligibility -- -D warnings
cargo test --offline --locked --test pdf_eligibility -- --nocapture --test-threads=1

export HEBI_PDF_EXAMPLES="$PWD/knowledge/data_room/raw/pdf/pdf20examples"
export HEBI_EPUB_EXAMPLES="$PWD/target/ps277-epub"
mkdir -p "$HEBI_EPUB_EXAMPLES"
PYTHONPATH=scripts python3 -B - <<'PY'
from pathlib import Path
from os import environ
from verify_m0 import EPUB, package
name = 'pkg-spine-progression_rtl'
package(EPUB / name, Path(environ['HEBI_EPUB_EXAMPLES']) / (name+'.epub'))
PY
cargo test --offline --locked --test compat --test pages --test pdf --test pdf_standard --test pdf_streams --test access -- --include-ignored --test-threads=3
cargo test --offline --locked --test reading --test sidecar -- --include-ignored --test-threads=3
```

本组原生检查未执行真实签名验证、原件写入、跨进程竞争写入、浏览器 UI、iOS、Windows、大文件性能或参考阅读器重跑。此前三种参考阅读器的行为记录见[对照研究](pdf-recovery.md)。
