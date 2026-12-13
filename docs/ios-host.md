# iOS 宿主示例

[ReadingView](../hosts/ios/Sources/HebiHost/ReadingView.swift) 接受本地 EPUB 或 PDF 文件 URL。两种格式共用 [Rust 阅读会话](../hosts/ios/src/reading.rs)、UniFFI 和独立的进度与批注文件。EPUB 在非持久 WKWebView 中显示静态 XHTML，PDF 用 UIKit 显示[核心绘制的瓦片](../hosts/ios/src/reading/pdf.rs)，不调用系统 PDF 查看器。这里的入口是 UIKit 应用内的 XCTest，不是带文件选择器的成品应用。

运行完整示例需要 Mac 和 iPhone 模拟器。只排查绑定、坐标和缓冲所有权时，可直接使用 [Swift](#swift) 或 [Windows](#windows) 探针。以下命令均在 `hosts/ios` 目录执行。

<a id="simulator"></a>

## 运行示例

准备 [Rust 工具链](../CONTRIBUTING.md#本地开发)（1.100.1）、Python 3.10+、Xcode、XcodeGen（`brew install xcodegen`）和 iOS 16 或更高版本的模拟器。用 `xcrun simctl list devices available` 选择系统版本不高于当前模拟器 SDK 的 iPhone，将下面的 `<UDID>` 替换为设备标识。命令适用于 Apple Silicon，Intel Mac 将第一行的目标换成 `x86_64-apple-ios`。

```sh
rustup target add aarch64-apple-ios-sim
export SIMULATOR_ID='<UDID>'
bash simulator.sh build

# 三选一：本地导入、联网获取同版样例，或仅跑离线对照。
HEBI_RTL_EPUB='/path/to/pkg-spine-progression_rtl.epub' \
HEBI_OFFSET_PDF='/path/to/PDF 2.0 with offset start.pdf' bash simulator.sh test
HEBI_FETCH_FIXTURES=1 bash simulator.sh test
bash simulator.sh test
```

[运行脚本](../hosts/ios/simulator.sh)从 Mac 动态库生成 Swift 代码、C 头文件和模块映射，再为模拟器构建 Rust 静态库。省略 `build`、`test` 参数可顺序完成两步。重新编译绑定后，XcodeGen 按 [Harness/project.yml](../hosts/ios/Harness/project.yml) 生成应用和测试包。XCTest 将视图加到应用窗口，读取包内的本地文件。

[夹具脚本](../hosts/ios/fixtures.py)把两份离线对照放到 `target/fixtures/`。本地导入时两个变量须同时指定，使用绝对路径。联网模式按 [M1 清单](../scripts/m1.json)的完整提交号下载 W3C RTL 成员并打包、下载 PDF Association 的 offset PDF。两种方式都检查 EPUB 成员摘要、PDF 原件摘要和源位置，校验失败不回退到对照。来源、换行规范和许可见[样例说明](m1-fixtures.md)。不提交外部原件或生成的绑定。

## 验收与证据

[原离线用例](../hosts/ios/Tests/HebiHostTests/ChapterTests.swift)与[文件阅读用例](../hosts/ios/Tests/HebiHostTests/ReadingTests.swift)共 11 项。另有[全量阅读、保存竞态与堆内存](../hosts/ios/Tests/HebiHostTests/MatrixTests.swift)三项。只跑离线对照应通过 9 项，跳过 5 项。只导入 RTL 与 offset 时应通过 11 项，跳过完整矩阵三项。[模拟器 CI](../.github/workflows/ios.yml)使用联网导入模式。终端的 `Test evidence` 指向本次 `target/ios-results.*` 目录，内有 `ChapterTests.xcresult`、`xcodebuild.log`、`platform.txt`（模拟器标识、系统和工具链版本）及 `fixtures.txt`（输入摘要）。CI 将结果目录及测试清单保留 14 天。

| 用例 | 检查内容 |
| --- | --- |
| `testSchemeAndAnchor`、`testCloseWhileWorking`、`testExplicitRelease` | 固定离线章节、DOM Range、2 × 2 像素和关闭后的归还。 |
| `testStaticAssetsAndSelection` | 离线 EPUB 含外链 CSS、Liberation Sans、PNG 和应被移除的脚本。核对计算样式、字体加载状态、图片解码及跨节点 `Blue moon` 的 UTF-16 端点与高亮。 |
| `testRTLReading` | 按左向前进 1→2→3→4，经目录回第三章。保存 `third`，改变字号和窗口宽度，重查选区，重开恢复。 |
| `testOffsetReading` | 头偏移 656、物理交叉引用位置 4904、实际 RGBA 与字形四边形。选取 `PDF 2.0`，缩放、顺时针旋转 90° 后反查 `P`，重开恢复高亮。 |
| `testTwoPageTurn` | offset 原件只有一页；离线两页 PDF 另验页对象 3→4→3 及像素变化。 |
| `testSuspendedExpiry` | 对两种格式发送 UIKit 生命周期通知，在后台推进可控时钟，检查恢复时旧表面仍不可见。 |
| `testSchemeCancellation`、`testCloseDuringNavigation`、`testHandshakeAndLeases` | 验证停止与重入、读取中关闭真实 WebView、过期资源、未知协议、迟到回执、重复归还，以及最终会话执行器、外部租借和预留字节归零。 |
| `testNativeMatrix` | 对照[九份主样例](m1-fixtures.md#native)，核对 WKWebView 的源范围、重排和字形，以及 [PDF 像素与定位](../hosts/ios/Tests/HebiHostTests/MatrixPDF.swift)。 |
| `testNativeRace` | 三页文件保存排队，重开后在 C，回 A 核对唯一高亮，检查重复确认、换源、撤权与过期。 |
| `testNativeHeap` | 在串行测试进程中打开 RTL 和三页 PDF，各跳转三次，记录 Rust 堆峰值。仅模拟器构建脚本启用 `simulator-metrics`。 |

在 Xcode 26.6、iPhone Air、iOS 26.5 模拟器上，[完整矩阵](m1-acceptance.md)的 14 项测试均通过，无跳过。另按输入清单核对 9 份样例的 40 个独立锚。在 Xcode 中打开结果包，查看 `reopened-rtl`、`reopened-offset` 两份附件，分别核对第三章的 `third` 和 PDF 的 `PDF 2.0` 高亮。

模拟器用例不代表实机挂起、系统快照或性能验证。许可由本地示例提供方发放，不包含商业授权服务、加密出版物解密或脚本隔离认证。只导入两份专项样例时仍需另跑[跨宿主完整矩阵](m1-fixtures.md#native)。

## 视图与缓冲生命周期

1. 在主线程调用 `ReadingView.open(file:directory:frame:)`，给出稳定的本地文件和专用的可写私有目录。必需协议版本为 1。Rust 在后台取得不超过 32 MiB 的快照并校验修订。示例按本地用户、文件名及内容摘要隔离[独立批注](sidecar.md)，不向原件写入，也不把私有目录视作加密存储。
2. 把 `book.view` 加入窗口，再调用 `try await book.show(index: book.index)`。`info.toc` 和 `show(index:)` 使用从 0 开始的逻辑顺序，`turn(left:)` 按书籍方向转换。每次重排、缩放或旋转都重新提交并确认帧，只有确认后才保存进度。
3. [协议处理器](../hosts/ios/Sources/HebiHost/ChapterView.swift)只交付当前挂载的静态 XHTML 和清单内资源，按会话、帧和期限检查，禁止正文脚本。主线程在独立客户端环境使用[源节点映射](../examples/web/cfi-map.js)读写 DOM Range。[选区接口](../hosts/ios/Sources/HebiHost/Selection.swift)中 `select()` 读取现有 EPUB 选区，`select("文本")` 可查找选取两种格式的文字，`hitPDF(_:)` 使用图像局部点。用 `save(_:)` 保存；不能复用旧布局的范围。
4. `expires` 是 `SessionClock` 上的绝对毫秒值，默认时钟从打开开始持续计时。退到后台立即移除旧视图，恢复前再次检查期限。关闭时调用 `close()`；已取得的宿主帧即使迟到仍显式归还。等待在途操作结束后用 `try await book.usage()` 检查回收情况。

<a id="swift"></a>

## Swift 跨语言验证

在安装了 Rust 和 Swift 的 Linux 或 macOS 环境运行[探针脚本](../hosts/ios/swift-abi.sh)。默认从当前宿主库生成 Swift 绑定。如需复用同版本绑定，将 `HEBI_SWIFT_BINDINGS` 指向包含 Swift 文件、头文件和模块映射的绝对目录。

```sh
bash swift-abi.sh
# 可选：准备或复用含 rtl.epub 与 offset.pdf 的已校验目录。
python3 -B fixtures.py target/probe-books --fetch
bash swift-abi.sh "$PWD/target/probe-books"
```

[Swift 探针](../hosts/ios/AbiProbe.swift)通过时输出以 `PASS Swift/UniFFI` 开头。无参数只做离线 ABI 对照；传入目录还会检查双格式会话、源位置、旋转和命中、进度、高亮、过期与回收。它不加载 UIKit 或 WebKit。

<a id="windows"></a>

## Windows 绑定验证

在 Windows x64 上，用 PowerShell 和 Python 3 验证同一份原生 DLL。需要 MSVC 链接器和默认 Cargo 输出路径。

```powershell
rustup run 1.100.1 cargo build --locked --lib
rustup run 1.100.1 cargo run --locked --features bindgen --bin generate -- generate -n -l swift -l python -o target/debug target/debug/hebi_ios.dll
python abi_probe.py
```

[Python 探针](../hosts/ios/abi_probe.py)通过时输出 `UniFFI ownership, source anchor, resource isolation and RGBA OK`。若无法导入 `hebi_ios`，检查 `target/debug/` 下是否同时有刚生成的 `hebi_ios.py` 和对应的 `hebi_ios.dll`。
