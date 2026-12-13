# M1 阅读能力与验收记录

2026-12-13，候选源码 `bf7320c5d980f6ea3085003bbc1c6c5de94abfbd`。**M1 软件验收通过，建议进入 M2.1 兼容性开发。** 三端分别通过 9 个阅读用例、40 个独立内容锚和保存竞态，合计 27/27、120/120。无 WebView 的墨水屏仅完成软件回放。实体面板和大文件性能仍未验收。

同一提交的 [Rust CI](https://github.com/hhubb22/hebi/actions/runs/49100249503) 在 Windows 和 Linux 通过。[iOS 模拟器 CI](https://github.com/hhubb22/hebi/actions/runs/49100249512) 的 14 项 XCTest 全部通过，无跳过。下载结果后，用[合并校验脚本](../scripts/m1_matrix.py)和相同输入逐项复核三个宿主的报告。

## 阅读与定位

| 宿主 | EPUB 样例 | PDF 样例 | EPUB 独立锚 | PDF 独立锚 | 竞态与重开 |
| --- | --- | --- | --- | --- | --- |
| Ubuntu 24.04 x86-64，Chromium Headless Shell 156.0.8078.4 | 4/4 | 5/5 | 20/20 | 20/20 | 通过，IndexedDB |
| Windows x64 10.0.26300，WebView2 158.0.4370.61、WinForms | 4/4 | 5/5 | 20/20 | 20/20 | 通过，FileStore |
| iPhone Air 模拟器，iOS 26.5，WKWebView、UIKit | 4/4 | 5/5 | 20/20 | 20/20 | 通过，FileStore |

计数单位是宿主与内容位置的组合。EPUB 的 20 个锚分别在初始、改字号、变视口、迟到字体重排、重开五个阶段核对。PDF 的 20 个锚分别在初始、缩放、旋转、重开四个阶段核对。每端 EPUB 5 个阶段均为 20/20，PDF 4 个阶段均为 20/20。逐阶段重放不增加独立锚数。各端的 `hits` 与清单的 `anchors` 逐项相等，包含原文、章节源范围或 PDF 页对象、字形及几何数据。

下表对应[共享清单](../scripts/m1.json)和[复验方法](m1-fixtures.md)。摘要列为本轮输入 SHA-256 的前 12 位。每格耗时为一次打开到首次显示确认及进度事务返回的毫秒数，包含本地读取。各宿主进程、窗口与字体初始化方式不同，不能据此比较平台性能。

| 样例 | 摘要 | 字节 | 关键断言 | 锚数 | Web ms | Windows ms | iOS ms |
| --- | --- | ---: | --- | ---: | ---: | ---: | ---: |
| rtl | 177add987a1e | 5090 | 横排、槽位 4→1，翻到 4 后目录回第 3 章 | 5 | 87.7 | 1418.2 | 1500.3 |
| writing | 8e289455cd53 | 4595 | 横排、右起竖排、左起竖排，后退回第 2 章 | 4 | 68.1 | 1543.9 | 2721.8 |
| orientation | 1ccce42638f5 | 5048 | 4 列的「テ」和「T」分别检查笔画像素 | 8 | 80.5 | 1474.0 | 1433.9 |
| font | 5696b5277ae5 | 107168 | 选择整行，核对 FrankyToys 的 glyf 轮廓与实际排版 | 3 | 87.5 | 1645.3 | 1548.0 |
| simple | 296d2a0b2ce1 | 5211 | 直线、虚线、色块、曲线与 Hello World 选区 | 2 | 69.8 | 58.4 | 163.3 |
| offset | a5b92313770f | 5264 | 物理偏移 4904，选中 PDF 2.0 | 5 | 85.8 | 46.6 | 69.1 |
| incremental | 9b25d59d0703 | 5607 | 最新流偏移 4876，Have 一处、Need 零处 | 5 | 73.4 | 51.7 | 75.2 |
| annotation | f3a018213564 | 4504 | 黄色外观，框内读到泰文，框外无命中 | 1 | 72.4 | 63.4 | 77.0 |
| utf8 | a7ca717ef062 | 13926 | 标题、三项目录、图像与两类说明、三行字形 | 7 | 68.7 | 79.8 | 164.6 |

- Web 使用 Node.js 24.22.2、Playwright Core 1.64.1、1120×780、DPR 1、sRGB。运行资产摘要前缀为 `ec76d0b895f5`。PDF 使用 Helvetica 替代字体。EPUB 实测包括 Liberation Serif、IPAGothic、包内 FrankyToys 和迟到的 Liberation Sans。
- Windows 使用 PowerShell 5.1、MSVC、C ABI v2、696×630 窗口、DPR 1 和 RGBA8 瓦片。DLL 与测试程序摘要前缀分别为 `be9f93401181`、`af3466b793ea`。EPUB 使用 Georgia、包内字体及 Liberation Sans。系统版本取自启动脚本。WinForms 测试进程的 `Environment.OSVersion` 返回兼容版本 6.2.9200.0。
- iOS 使用 macOS 26.7.3、Xcode 26.6、Swift 6.3.3、XcodeGen 2.49.0，测试包可执行文件摘要前缀为 `b7c7145d7a4d`。视图 320×480 点、DPR 3、DeviceRGB。WKWebView 使用 WebKit 默认字体、包内字体与 Liberation Sans，PDF 使用 Helvetica 替代字体。授权来自本地测试提供方。
- 主样例都是公开本地文件。原生测试在真实章节或页面上挂载测试用的目录控件和详情标记。它们验证资源、排版、坐标及交互接口，普通阅读窗口没有提供全部这些控件。阅读结果需同时满足截图、操作、命中与原件摘要检查。
- Windows 初测发现选区背景干扰字形方向测量，且矩形描边的半像素边界换算偏移。改为透明选区并按设备轴测量描边中心后重跑全部样例，未改清单预期。
- [iOS 首轮](https://github.com/hhubb22/hebi/actions/runs/49095431103)的 13 项 XCTest 通过，矩阵校验只通过 8/9。系统选区覆盖笔画，改为在建立选区前截图。[一次编译失败](https://github.com/hhubb22/hebi/actions/runs/49097359915)没有运行测试。修正测试包路径后，[复测](https://github.com/hhubb22/hebi/actions/runs/49098513117)仍有一例失败，截图取样框偏到了相邻字符。现将窗口放在安全区域内，按截图上独立的定位点换算 CSS 坐标。检查 `ink-0.png` 到 `ink-7.png` 时可用 `orientation.json` 中的 `pixelBoxes` 逐个核对，角度阈值与预期均保持不变。

## 保存和补充能力

| 项目 | 本次结果及适用范围 | 复验入口 |
| --- | --- | --- |
| M0 结构、原生位置、阅读会话 | Rust 1.100.1，WSL2，外部结构 EPUB 7/7、PDF 7/7。含外部对照的根包测试 225 项通过，0 失败、0 跳过。覆盖受限横竖排分页、CFI、PDF 流、字体与外观 | [结构回归](../scripts/verify_m0.py)、[原生分页](epub-pages.md)、[PDF 成像](pdf-graphics.md) |
| 进度与独立批注文件 | FileStore 与 IndexedDB 各恢复 4 条记录，最新版本 3、冲突 1 条。Web 双标签页复验回执重放、旧帧、写入中撤权和换源。Windows 双线程双窗口让真文件锁阻塞保存，跳过 B 的确认，再送迟到、重复确认并撤权。iOS 在串行队列提交真实写入，翻至 C 并旋转后才取回保存结果，复送旧帧和重复确认，另验换源、撤权及过期。三端均在 C 重开，A 的高亮只有一条 | [Web 时序](sidecar.md#web-翻页与保存竞态回放)、[Windows 驱动](../hosts/desktop/Matrix.cs)、[iOS 回放](../hosts/ios/Tests/HebiHostTests/MatrixTests.swift) |
| EPUB 脚本 | 独立 Chromium 临时宿主的授权 FXL spine 和流式章节内嵌容器均通过。默认拒绝、回退、撤权和重开另验。普通阅读器仅显示静态内容，未启用流式 spine 脚本 | [授权样书](epub-scripting.md)、[普通 iframe 限制](web-host.md#出版物脚本隔离测试) |
| PDF Standard | R6 两份合成输入，Rust 与 Web 独立预览分别验证 User、Owner、拒绝和撤权。User 仅显示，Owner 允许内存索引。普通文件选择器不打开加密 PDF | [权限对照](pdf-standard.md#离线复验) |
| EPUB IDPF 与固定版式 | Chromium 中正确标识还原 Lobster，错误标识使用系统字体。另验固定版式右页、空槽、裁剪与命中 | [字体与版式](epub-static.md#复验) |
| 离线 OCR | Ubuntu x86-64，Tesseract 5.3.4 英文模型，无网络命名空间测试 12/12。扫描页 7 词、混合页 5 词能查找、定位和高亮，原生标题保留一份。未接入网页或 Windows 阅读窗口 | [扫描与混合页](desktop-ocr.md#从仓库根目录复验) |
| 无 WebView 墨水屏 | 600×800 软件面板，Gray8 与 1-bit。每组 50 次翻页、高亮局刷 50/50、无变化跳过 100/100、区外差异 0。单次只运行一笔解码。实物显示耗时、残影、波形、功耗未测 | [原生与软件面板回放](eink.md#无-webview-的软件回放) |

## 性能与未测条件

首屏目标要求 EPUB、PDF 各至少一份 ≥500 MiB 的样例，在参考设备上各冷启动至少 20 次，p95 ≤2 秒，通常首屏读取 ≤5%。本轮只有小文件单次观察。iOS 模拟器的 `writing` 为 2,721.8 ms，单次超过 2 秒，不能据此计算 p95。三个示例均使用完整内存快照，按输入字节计读取 100%，比 5% 高 95 个百分点。示例有 32 MiB 上限，未运行大文件和参考设备冷启动，不能据此判定正式预算达标。

[三次跳转补测](m1-fixtures.md#memory)使用 RTL 和三页 PDF 对照。单位为字节。

| 测量对象 | RTL EPUB | 三页 PDF | 口径 |
| --- | ---: | ---: | --- |
| Windows C ABI | 47,106 | 551,053 | 软件回执，Rust 活跃堆峰值 |
| Linux C ABI | 64,349 | 568,296 | 软件回执，Rust 活跃堆峰值 |
| iOS 模拟器 | 39,654 | 9,075,470 | WKWebView 与 UIKit 显示，Rust 活跃堆峰值，含 UniFFI |
| Chromium | 1,835,008 | 9,961,472 | 四次显示后观察到的 WASM 线性内存容量最大值 |

原生测试的堆峰值包含输入快照、解析、当前页和测试开销。WASM 容量与活跃堆无法直接比较。三端在参考设备上的常驻缓存与在途解码峰值距 128 MiB 目标的差值、WebView、GPU、进程峰值均未测。

本次墨水屏软件回放共 8 组，按各组 50 个样本分别取 p95 后，翻页的最高值为 3.671 ms，高亮为 0.656 ms。参考配置的提交前 CPU 目标分别为 200 ms 和 50 ms。活跃堆峰值 5,036,895 B，像素峰值 3,366,400 B，分别低于 48 MiB、12 MiB。这两项有重叠，不能相加。参考设备上的 CPU 和面板耗时仍未测。

## 退出条件与后续范围

按 [PS-264](https://linear.app/kakenhe/issue/PS-264) 对缺少实物时的约定，保留无 WebView 软件回归，明确登记实机未测。当前证据支持开始 M2.1 的兼容性开发。墨水屏设备交付仍需固定面板、驱动、固件、波形、对齐和供电，实测刷新、残影与延迟。要确认大文件预算，还需支持按需读取，并在参考设备复测。

后续修改按[复验入口](m1-fixtures.md#native)从同一提交构建三端。若失败，先查看具体样例的 `error`、阶段和锚序号，再对照 `screen`、`operation`、`hits` 及截图。

M1 的结论只适用于已测样例和配置。EPUB 2.0.1 正式支持、异常文件恢复、更多原生 EPUB CSS、FXL、SVG、MathML、PDF 原件增量写回与签名、复杂字体和过滤器、透明混合与色彩管理、扩展 DRM、全面脚本互操作、复杂 OCR 去重与几何映射均留在 M2–M3。当前批注使用 sidecar，原始出版物保持不变。
