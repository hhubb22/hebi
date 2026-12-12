# PS-217 · M0 端到端验收与架构验证

2026-12-12。核心与宿主基线为 `9115479`，PS-217 增加测试、离线复验脚本和本报告。按[阶段退出条件](architecture-reference.md#milestones)，**建议进入 M1**。结构读取、原生位置保存与恢复、显示确认、宿主桥接及软件刷新已有可复验结果。当前证据只支持原型阶段的决定，无法据此承诺整书排版、商业 DRM 或真机性能。

## 怎么复验

从仓库根目录运行。需要 Python 3、Rust 1.100.1 和本地知识库。W3C 展开目录位于 `knowledge/data_room/raw/epub/epub-tests/tests`，PDF Association 样例位于 `knowledge/data_room/raw/pdf/pdf20examples`。仓库不分发这些材料。

```sh
python3 scripts/verify_m0.py
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --lib --target wasm32-unknown-unknown
```

WSL2 x86_64、Rust 1.100.1、本地 huacnlee/cargo 0.103.0-2。脚本在临时目录打包，先写不压缩的 mimetype，固定条目顺序与时间戳，输出每个文件的 SHA-256，再启用全部外部测试。本轮 75 项通过，0 失败，0 跳过。直接运行默认 Cargo 测试将跳过 7 项外部用例。表中摘要为本轮 SHA-256 前 12 位，EPUB 压缩器版本或原文换行变化可能导致包摘要不同。

## 结构检查

[EPUB 测试](../tests/publication.rs) 逐项核对 OPF、manifest、spine、资源路径和目录目标。7/7 的包文档均为 `EPUB/package.opf`，导航文档为 `EPUB/nav.xhtml`。最后一项显式 RTL，其余使用默认方向。

| EPUB 文件名（省略 .epub） | manifest 项 | spine 项 | 目录链接 | 摘要 |
|---|---:|---:|---:|---|
| cnt-css-fonts_ot | 3 | 1 | 1 | 31757fd52d32 |
| cnt-mathml-support | 2 | 1 | 1 | d7c8be067d48 |
| cnt-svg-css | 2 | 1 | 1 | a5ddd5e8ebb3 |
| css-epub-text-orientation | 3 | 2 | 1 | 979ea7b8bf35 |
| css-epub-writing-mode | 4 | 3 | 1 | 0a226c3752ea |
| lay-fxl-page-spread-right | 8 | 4 | 4 | ea2d0378fb9d |
| pkg-spine-progression_rtl | 5 | 4 | 4 | f522987953e5 |

[PDF 引导](../tests/pdf.rs)与[页树检查](../tests/pages.rs) 7/7 通过。xref 为相对 PDF 头的逻辑偏移，按新到旧列出。有效版本均为 2.0，增量样例由 Catalog 覆盖文件头。

| PDF 文件名（省略 .pdf） | 头偏移 | 头版本 | xref | 页数 | 页对象号 | 摘要 |
|---|---:|---|---|---:|---|---|
| PDF 2.0 image with BPC | 0 | 2.0 | 8589 | 1 | 3 | fc517dd0d4c7 |
| PDF 2.0 UTF-8 string and annotation | 0 | 2.0 | 4206 | 1 | 5 | f3a018213564 |
| PDF 2.0 via incremental save | 0 | 1.7 | 5342、4287 | 1 | 4 | 9b25d59d0703 |
| PDF 2.0 with offset start | 656 | 2.0 | 4248 | 1 | 4 | a5b92313770f |
| PDF 2.0 with page level output intent | 0 | 2.0 | 10137 | 2 | 3、4 | 7c13afe3078a |
| pdf20-utf8-test | 0 | 2.0 | 13258 | 1 | 12 | a7ca717ef062 |
| Simple PDF 2.0 file | 0 | 2.0 | 4851 | 1 | 4 | 296d2a0b2ce1 |

## 两次独立重开

[集成测试](../tests/m0.rs) 使用真实文件、格式解析器、Session、View 和 Locator。固定夹具的修订标识由测试指定，授权通过事件模拟，画面与命中几何用编号表示。保存介质是内存字节串。关闭后丢弃旧视图和候选列表，从磁盘重新读取文件、重建候选并要求 Exact 匹配。两条路径的保存记录均能逐字节重编码，另有[原生定位用例](../tests/locator.rs)覆盖点、范围和不同目标。

- RTL EPUB 按 spine 顺序前进两次，核对第三项 `EPUB/content_003.xhtml` 的正文第二段文本节点。样例 CFI 和节点路径按已知结构构造，尚无通用 CFI 解析器。
- offset PDF 验证 656 + 4248 = 4904，并在物理位置读到 xref。仅一页，在对象 4 0 的 CropBox 内选取高度的 75%、50%、25% 三个位置，恢复第三个四边形。未将同页移动计为翻页。

| 双格式故障注入 | 判定及结果 |
|---|---|
| 字节与内容边界 | 最后一个字节可读，越过 EOF 一字节返回 OutOfBounds。拒绝不存在的第 5 个 spine 项和第 2 页。通过 |
| 取消 | 正常令牌可打开，预取消令牌经各自解析器返回 Cancelled。通过 |
| 过期修订 | 首次远程读取成功，第二次版本变化返回 SourceChanged。相同锚在无上下文的新修订中为 Missing。通过 |
| 回调乱序 | B 的确认分别在 C 显示前后到达，进度只从 A 切到 C。重开后拒绝旧实例的绘制结果。通过 |
| 撤权 | 旧实例撤权无效。当前实例在提交后、确认前撤权，宿主收到 Locked 后关闭视图，拒绝迟到确认并清空命中几何。通过 |

## 宿主和设备证据

| 路径 | 验证范围与结果 |
|---|---|
| [Web](web-host.md) | Windows Edge 159.0.4402.55 无头模式，视口缩窄后锚点纵坐标从 4 变为 76，Worker 校验 4096 个像素，剩余租借 0 |
| [桌面](desktop-host.md) | Windows WebView2 158.0.4370.61，双窗口锚点纵坐标均从 40 变为 160，源替换、脚本隔离、RGBA8 和迟到回调检查通过，活动句柄归零 |
| [iOS](ios-host.md) | [同一核心提交的模拟器运行](https://github.com/hhubb22/hebi/actions/runs/48976063688) 中 UIKit 宿主 3/3 通过，覆盖自定义协议、DOM、像素、销毁和显式释放。未测真机 |
| [墨水屏](eink.md) | 首次全刷，50 次局刷逐次与目标全刷逐字节一致，50 次重复提交跳过。[联合测试](../tests/presentation.rs)覆盖迟到确认更新物理基准、丢失确认后排空设备和全刷恢复 |

## 风险与下一阶段

- 三端运行固定章节或绘制指令。M1 先把真实 EPUB 与 PDF 选定样例接到宿主，以每种格式 20 个锚点验证重排、旋转和缩放后的恢复，避免桥接通过却无法阅读真实页面。
- 本次覆盖快照版本变化、授权代次和显示回执。尚未证明真实授权服务、持久化事务、保存回执乱序及各写入阶段崩溃后无重复批注。进入写回前补故障注入和操作幂等验证。
- 软件面板只证明像素与时序。尚未测真机波形、残影、刷新耗时或整机资源峰值。M1 选定参考设备，分别测核心、像素、WebView 与 GPU 占用，核对 48 MiB 核心及 12 MiB 像素目标。
