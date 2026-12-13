# M2.1 兼容性与跨宿主验收

2026-12-13，[PS-280](https://linear.app/kakenhe/issue/PS-280) 使用候选提交 [66c73dd](https://github.com/hhubb22/hebi/commit/66c73dd08d6e5b367ef559550baef8315746affb)。[Rust CI](https://github.com/hhubb22/hebi/actions/runs/49122922073) 在 Windows 和 Linux 上通过。本文沿用 [M1 的验收口径](m1-acceptance.md)，所有计数均来自本次复验。

**M2.1 软件验收通过，建议进入 M2.2。** M0 的 7 本 EPUB 和 7 份 PDF 结构回归通过。三端完成 27/27 个阅读用例、120/120 个独立锚点及各自的并发保存和重开。62 组严格与兼容模式检查均符合预期，其中有 19 组预期拒绝。OPF 0 仍与上游预期不符，原书的原生界面、大文件性能和实体墨水屏尚未验收。

## M0 结构与定位

在 Ubuntu 24.04 x86-64（WSL2）用 Rust 1.100.1、Python 3.14.10 离线运行 [M0 脚本](../scripts/verify_m0.py)。根包 258 项通过，0 失败、0 跳过。W3C EPUB 结构 7/7，PDF Association 文件 7/7。另有 7 本章节对照。核对了逻辑阅读顺序、重复资源的出现序号、CFI 与 UTF-16 源范围、PDF 目标页和位置序列化往返、换源与迟到回执。宿主结果校验器的 9 项 Python 测试另计。

下表为输入 SHA-256 前 12 位，按脚本输出顺序列出。M0 使用 Deflate，M1 跨平台打包用 Stored 并规范换行。两轮 EPUB 应分别对照各自的摘要。

| 输入 | 依次对应的摘要 |
| --- | --- |
| EPUB 字体、MathML、SVG CSS、文字方向、书写模式、固定右页、RTL | `31757fd52d32`、`d7c8be067d48`、`a5ddd5e8ebb3`、`979ea7b8bf35`、`0a226c3752ea`、`ea2d0378fb9d`、`f522987953e5` |
| PDF UTF-8 批注、BPC、增量、偏移头、页面输出意图、简单页、UTF-8 测试页 | `f3a018213564`、`fc517dd0d4c7`、`9b25d59d0703`、`a5b92313770f`、`7c13afe3078a`、`296d2a0b2ce1`、`a7ca717ef062` |

## M1 逐端回归

三端从候选源码构建，使用[同一份固定清单](../scripts/m1.json)。分别检查[实际画面、操作与源位置](m1-fixtures.md)，再用[合并脚本](../scripts/m1_matrix.py)对照输入摘要、阶段和命中结果。下载 iOS 产物后，在 Linux 重新运行[原生结果检查](../scripts/native_results.py)，两套原生截图与原始报告相符。Web 另有两份自带对照通过，未计入下表。

| 宿主 | EPUB 阅读 | PDF 阅读 | EPUB 锚 | PDF 锚 | 并发保存与重开 |
| --- | ---: | ---: | ---: | ---: | --- |
| Chromium Headless Shell 156.0.8078.4 | 4/4 | 5/5 | 20/20 | 20/20 | IndexedDB 通过 |
| WinForms 与 WebView2 158.0.4370.61 | 4/4 | 5/5 | 20/20 | 20/20 | FileStore 通过 |
| iPhone Air 模拟器，iOS 26.5，WKWebView 与 UIKit | 4/4 | 5/5 | 20/20 | 20/20 | FileStore 通过 |

同一锚在同一宿主只计一次。EPUB 分别在首次显示、改字号、变视口、迟到字体重排、重开后逐一核对 20 个源范围。PDF 在初始、缩放、旋转、重开后各核对 20 个字形或几何位置。每端均核对 RTL 顺序、横竖排、字形方向与嵌入字体，以及 PDF 路径、偏移头、最新修订、批注外观与 UTF-8 文本。未发现本次候选相对 M1 的功能回归。

下表为一次打开到首次显示确认和进度事务返回的时间，单位为毫秒。三端读取的字节和摘要完全一致。窗口初始化、字体和构建配置不同，时间不能直接用于平台排名。

| 样例 | SHA-256 前 12 位 | 字节 | 每端锚数 | Web | Windows | iOS |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| rtl | `177add987a1e` | 5090 | 5 | 72.4 | 1538.6 | 1261.8 |
| writing | `8e289455cd53` | 4595 | 4 | 87.4 | 1687.8 | 1792.0 |
| orientation | `1ccce42638f5` | 5048 | 8 | 79.8 | 1503.6 | 1535.9 |
| font | `5696b5277ae5` | 107168 | 3 | 85.9 | 1647.8 | 1395.2 |
| simple | `296d2a0b2ce1` | 5211 | 2 | 82.9 | 57.6 | 108.7 |
| offset | `a5b92313770f` | 5264 | 5 | 67.3 | 71.0 | 66.5 |
| incremental | `9b25d59d0703` | 5607 | 5 | 83.6 | 56.3 | 132.0 |
| annotation | `f3a018213564` | 4504 | 1 | 80.4 | 64.0 | 314.3 |
| utf8 | `a7ca717ef062` | 13926 | 7 | 86.0 | 76.4 | 221.1 |

- Web 使用 Playwright Core 1.64.1，本地公开文件，1120×780，DPR 1，sRGB。资产摘要前缀 `64e9cf0bc44a`。双标签页回放验证翻到 C、旧帧失效、换源和撤权，结束时两组 Worker 的缓冲计数归零。
- Windows x64 10.0.26300，PowerShell 5.1，MSVC，WebView2 SDK 1.0.4370.26。公开快照，696×630，DPR 1，sRGB。DLL 和测试程序摘要前缀分别为 `853233f476d5`、`2c850fb767af`。文件锁阻塞真实保存，双窗口回放迟到帧和重复确认。另验换源、图片与字体加载、关闭后句柄和缓冲归零。
- [iOS 模拟器 CI](https://github.com/hhubb22/hebi/actions/runs/49122921891) 14 项 XCTest 通过，0 跳过。macOS 26.7.3、Xcode 26.6、Swift 6.3.3、XcodeGen 2.49.0，320×480 点，DPR 3，DeviceRGB，本地测试许可。测试包摘要前缀 `afc8b06f0d8b`。串行队列写入后延迟接收回执，验证翻页、旋转、旧帧、重复确认、换源和授权过期。

三端均从 C 页重开，回到 A 页只有一条高亮。原生界面使用测试控件检查更多目录和命中信息，普通阅读窗口的功能范围见 [Windows](desktop-host.md) 和 [iOS](ios-host.md) 指南。

## 两种解析模式

[回归清单](../scripts/compat.json)固定了 31 个输入的版本、来源、摘要及两种模式的预期。使用 Node.js 24.22.2、公开本地文件、release `web_reader.wasm`，SHA-256 为 `317e7477654ac8d497f4517bcef12a78b97f3dae102e9b992dc570aec2ba0e8f`。按[验证脚本](../scripts/verify_compat.py)逐项核对阶段、输出和诊断。恢复指接受受限异常并标明修复，降级指仍能交付可用部分。预期拒绝只表示命中拒绝条件。

| 文件组 | 严格正常 | 恢复 | 降级 | 拒绝 | 兼容正常 | 恢复 | 降级 | 拒绝 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| EPUB 2.0.1 | 5 | 0 | 0 | 4 | 5 | 2 | 2 | 0 |
| EPUB 3 | 7 | 0 | 1 | 5 | 7 | 3 | 2 | 1 |
| OPF 0、混用 OPF 2 与 EPUB 3 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 2 |
| PDF 1.7 | 1 | 0 | 0 | 2 | 1 | 1 | 0 | 1 |
| PDF 2.0 | 2 | 0 | 0 | 0 | 2 | 0 | 0 | 0 |
| PDF 从 1.7 增量更新至 2.0 | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 0 |
| PDF 9.9 负例 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 1 |
| 合计 | 16 | 0 | 1 | 14 | 16 | 6 | 4 | 5 |

62 组均符合已登记的预期，意外失败 0，未执行 0。Chromium 另按默认兼容模式打开相同的 31 个输入，26 个进入可读状态，另外 5 个按预期拒绝。章节返回 XHTML、显示空白和占位图均不能证明图像或文字已经显示。下列专项另查画面和交互。

### 原有 12 组 WASM 对照

用知识库 `runs/expansion-02/evidence/web-reader.json`（`9549c18`）逐份核对原始字节。12 个摘要均与[仓库基线](../scripts/compat-before.json)和本次输入相同。旧版只有默认模式。下表的正常读取限于被测试的章节。

| 样例 | 旧版结果 | 本次严格 | 本次兼容 |
| --- | --- | --- | --- |
| `text`、`deflate-0806`、`img-text` | 生成章节 | 正常 | 正常 |
| `stored-0816`、`deflate-0816` | 打开时拒绝 | 拒绝 | 分别验证首项和压缩成员后恢复 |
| `epub2-minimal`、`epub2-ncx` | 打开时拒绝 | 正常 | 正常，按 EPUB 2 读取 NCX |
| `svg-wrapper`、`img-only` | 分别为不支持 SVG、空章 | 正常 | 正常，保留图像位置 |
| `bad-link` | 打开时拒绝 | 拒绝 | 目录降级，按 spine 补列 |
| `v2-attr` | 打开时拒绝 | 拒绝 | 拒绝，单改版本号没有补齐 EPUB 2 的目录声明 |
| `backward` | 打开时拒绝 | 拒绝 | 拒绝，W3C 期望打开的 OPF 0 仍未支持 |

### EPUB 的显示与恢复

- [图像对照](epub-images.md) `image-book` 在 Chromium 的 11 次显示均采到红、蓝两侧的实际像素，宽度从 637 变为 424 CSS 像素时仍为 2∶1。重开定位到纯图封底和重复封面，损坏图片没有推进进度，返回正文仍有原高亮。
- [局部失败对照](compatibility.md#epub-目录和局部故障)保留有效子节点。循环替代的失败章仍在原位置，读者可以继续或返回目录。缺图但正文可读时两种模式均报告降级。路径越界、损坏的 CRC、取消和资源超限均未通过回退绕过检查。[UTF-16 对照](epub-legacy.md)跨节点高亮在五个阶段一致。
- [上游样例与公开复现](epub-upstream.md)共 19 份。严格模式 10 份交付章节、9 份预期拒绝，兼容模式 15 份交付章节、4 份预期拒绝。Chromium 实跑 `valid`、`lost-cover` 和 calibre 原书，分别核对 157、156、22 次跳转。第三方阅读器和 EPUBCheck 程序未重跑。
- [本地 EPUB 2 原件](epub-hosts.md)严格模式在探测期拒绝。兼容模式无需转换，Chromium 读完 32 项，图像封面和封底可见。157 个 NCX 节点中首个封面目标缺失，另外 156 个跳转全部通过，含 125 个片段。重开 4 次、改字号和高亮均通过。两端 Rust 适配器在 Linux 分别通过原件和三份合成输入的重开测试。原书未交给 Windows 窗口或 iOS 模拟器，原生界面结果仅适用于下方 M1 样例。复验前后字节一致，不发布原书、正文、标识或阅读记录。

### PDF 读取与 M2.3 原件修改

[15 份修订样例](pdf-recovery.md)另做了 30 次检查。两种模式均能取到普通表、流、偏移头、增量和混合引用的目标页。严格模式 6 个出图、9 个拒绝。兼容模式另恢复 3 个，分别是 1.7 和 2.0 的传统表前单个 LF、文件尾单个 NUL。余下 6 个拒绝，包括指回旧表的 `stale`，两种模式均报告 `revision_conflict`。未出现回退到旧页后报成功的情况。

Web 未获得原件修改授权，常规出图的 6 份均返回 `permission`，恢复的 3 份均返回 `recovered`。另以模拟授权执行 [8 项原生测试](../tests/pdf_eligibility.rs)。M2.3 必须在提交前复核会话、读与批注及原件修改权限、稳定身份和全文件 SHA-256、未签名证据、修订及目标页。当前仅在完整单节传统表和单节字节预算内做肯定判断（默认 4 MiB）。加密、恢复、签名未知或对象归属无法确认均拒绝。实际增量写入和密码学签名验证未执行。[独立批注文件](sidecar.md)另行授权。

## 权限、存储与资源预算

| 范围 | 本次结果 |
| --- | --- |
| [独立批注存储](sidecar.md) | FileStore 和 IndexedDB 都恢复 4 条记录，最新版本 3，保留 1 个冲突。复验了写入中撤权和提交后拒收回执。 |
| [脚本与外部加载](epub-scripting.md) | 普通阅读窗口保持静态。Chromium 独立宿主默认阻止作者脚本，仅在明确许可下让指定测试书的固定版式章节与流式内嵌容器运行。撤权、回退和重开通过。原生适配器拒绝外部目标，Windows 双窗口另验包内图片、样式和字体。普通 iframe 关闭后仍有来源存储，不能用来承载获准脚本。 |
| [PDF Standard R6](pdf-standard.md) | Rust 与 Chromium 单页预览均复验两份合成输入。User 仅显示、Owner 可建内存索引，拒绝和撤权生效。普通文件选择器未开放加密文档。 |
| [固定版式和字体](epub-static.md) | Chromium 复核右页空槽、裁剪和命中。IDPF 正确标识恢复 Lobster，错误标识走系统字体。 |
| [离线 OCR](desktop-ocr.md) | WSL2 独立网络命名空间下，Tesseract 5.3.4、英文模型，12/12。含扫描页和混合页的识别与定位。未接入普通阅读窗口。 |
| [墨水屏回放](eink.md) | 600×800 软件面板，共 8 组 Gray8 或 1-bit 输出。每组各 50 次翻页与高亮，局刷 50/50，无变化跳过 100/100，区外变化 0。各组 CPU p95 最大值为翻页 3.060 ms、高亮 0.825 ms。活跃堆和像素峰值分别为 5,036,895 B、3,366,400 B，两者有重叠。实机刷新、延迟和功耗未测。 |

### 三次跳转与未测预算

| 计量对象 | RTL EPUB（字节） | 三页 PDF（字节） |
| --- | ---: | ---: |
| Windows C ABI，Rust 活跃堆峰值 | 47,169 | 551,180 |
| Linux C ABI，Rust 活跃堆峰值 | 64,455 | 568,466 |
| iOS 模拟器，含 UniFFI 的 Rust 活跃堆峰值 | 38,870 | 9,074,702 |
| Chromium，WASM 线性内存容量最大值 | 1,900,544 | 10,027,008 |

C ABI 计量使用软件显示回执，iOS 使用实际模拟器视图。WASM 容量与活跃堆口径不同。参考设备的 128 MiB 核心预算、WebView、GPU、整进程峰值均未验收。

主样例只有 4,504 至 107,168 字节。各端为完整快照，读取量为文件的 100%，高于通常首屏 5% 的目标。当前示例上限 32 MiB，未按 EPUB 和 PDF 各至少 500 MiB、各冷启动至少 20 次的条件复测，不能认定 p95 达到 2 秒目标。

## M2.2 复测重点

1. 改动 SVG、排版或回退策略时，复跑图像页像素、重复章节、混排高亮和损坏章节路径。单张包内位图之外的复杂 SVG 仍须单独验收。
2. 保留 OPF 0 和混合版本负例。若扩展支持，先补版本依据与可验证的目录规则。原生窗口还需逐端验证原书的完整 NCX 小节、图像实际绘制、字号变化和高亮。
3. 接入按需读取后在参考设备上测大文件，单列内存、读取量和冷启动。涉及存储、权限或定位的改动都需复跑三端矩阵，并继续独立核对 M2.3 的原件写回资格。

## 复验入口

使用同一候选的干净检出。按[参与指南](../CONTRIBUTING.md)准备工具链、[浏览器](web-host.md#浏览器复验)、[固定样例](m1-fixtures.md#离线导入及预期来源)及 [EPUB 上游输入](epub-upstream.md#离线复验)。下列命令在仓库根目录执行。`target/m1-inputs` 须为新路径。保留输出，任一命令失败先查对应样例的阶段和诊断。

```sh
set -e
git rev-parse HEAD
mkdir -p target
python3 -B scripts/verify_m0.py > target/m0.log
python3 -B scripts/test_verify_m1.py
cargo build --locked --release --target wasm32-unknown-unknown --target-dir target --example web_reader --example sidecar
python3 -B scripts/verify_compat.py --external --browser > target/compat.json
python3 -B scripts/verify_epub_legacy.py
python3 -B scripts/verify_epub_upstream.py --external
python3 -B scripts/pdf_recovery.py --check > target/pdf.json
cargo test --locked --test pdf_eligibility -- --nocapture --test-threads=1
python3 -B scripts/native_m1.py target/m1-inputs
python3 -B scripts/verify_m1.py --host web --driver node examples/web/reading.mjs
python3 -B scripts/verify_m1.py --external --prepared target/m1-inputs --host web --driver node examples/web/reading.mjs > target/m1-web.json
node examples/web/races.mjs
node examples/web/memory.mjs target/m1-inputs
```

在 Windows 和 macOS 按[原生矩阵](m1-fixtures.md#native)运行，导入各端的完整验证报告。可从 [iOS 工作流](https://github.com/hhubb22/hebi/actions/runs/49122921891) 的 `ios-chapter-tests` 找到 `ios.json`。工作流产物有保留期限，过期后须在相同提交重跑。用下列命令复核三端，不传某一端会得到 `not-run` 和非零退出码。

```sh
python3 -B scripts/m1_matrix.py --prepared target/m1-inputs --web target/m1-web.json --desktop target/m1-desktop.json --ios target/m1-ios.json
```

保存竞态、[三次跳转](m1-fixtures.md#memory)、[Windows 双窗口](desktop-host.md#运行自动检查)、[原件与合成书](epub-hosts.md#复跑)及上表的专项须分别执行。只有获准的本地操作者可使用原件。缺少原件时登记未测，不能以合成书替代。
