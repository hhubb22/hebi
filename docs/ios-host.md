# iOS 宿主示例

[iOS 适配器](../hosts/ios/Cargo.toml)通过 UniFFI 把 Hebi 核心库接到 Swift。[章节视图](../hosts/ios/Sources/HebiHost/ChapterView.swift)用 WKWebView 显示固定的离线章节，查询文字位置，并将 Rust 绘制的 RGBA8 像素交给主线程。

运行完整示例需要 Mac 和 iPhone 模拟器。只排查资源、坐标和缓冲所有权时，可直接使用 [Swift](#swift) 或 [Windows](#windows) 探针。以下命令均在 `hosts/ios` 目录执行。

<a id="simulator"></a>

## 运行示例

准备 [Rust 工具链](../CONTRIBUTING.md#本地开发)、Xcode、XcodeGen（`brew install xcodegen`）和 iOS 16 或更高版本的模拟器。用 `xcrun simctl list devices available` 选择系统版本不高于当前模拟器 SDK 的 iPhone，将下面的 `<UDID>` 替换为设备标识。命令适用于 Apple Silicon，Intel Mac 将第一行的目标换成 `x86_64-apple-ios`。

```sh
rustup target add aarch64-apple-ios-sim
SIMULATOR_ID='<UDID>' bash simulator.sh
```

[运行脚本](../hosts/ios/simulator.sh)从 Mac 动态库生成 Swift 代码、C 头文件和模块映射，再为模拟器构建 Rust 静态库。XcodeGen 根据 [Harness/project.yml](../hosts/ios/Harness/project.yml) 生成 UIKit 应用。XCTest 在应用进程中将章节视图挂到窗口上。

[三个用例](../hosts/ios/Tests/HebiHostTests/ChapterTests.swift)都应通过。若运行失败，终端中的 `Test evidence` 指向本次结果目录，可检查 `xcodebuild.log` 和 `ChapterTests.xcresult`。

| 用例 | 检查内容 |
| --- | --- |
| `testSchemeAndAnchor` | 通过自定义协议加载章节，核对 DOM Range 文本、非空矩形和 2 × 2 RGBA 像素。 |
| `testCloseWhileWorking` | 关闭后不再收到迟到的显示回调，视图能够释放。 |
| `testExplicitRelease` | 一次只允许一帧在途，关闭后拒绝读取，缓冲只能归还一次。 |

示例不覆盖真机性能、受保护的 EPUB 和后台许可到期。

## 视图与缓冲生命周期

- `ChapterView` 在主线程管理非持久 WKWebView，正文脚本默认关闭。协议处理器只在工作队列获取资源，任务停止后不再回调 WebKit。
- Rust 返回元素 ID 和 UTF-16 半开区间。客户端脚本在独立环境内创建 DOM Range，返回 CSS 视口像素。重排后应重新查询。
- CPU 帧在后台队列生成，主线程同步提交，回调结束后显式归还租借。宿主持有一帧时，适配器拒绝下一帧。旧回执不能释放新帧。
- 卸载视图时调用 `close()`。销毁后丢弃迟到的显示结果，仍须归还已取得的租借。Swift 包装对象析构时释放 Rust 句柄，已复制的像素仍归宿主持有。

<a id="swift"></a>

## Swift 跨语言验证

在安装了 Rust 和 Swift 的 Linux 或 macOS 环境运行[探针脚本](../hosts/ios/swift-abi.sh)。默认从当前宿主库生成 Swift 绑定。如需复用同版本绑定，将 `HEBI_SWIFT_BINDINGS` 指向包含 Swift 文件、头文件和模块映射的绝对目录。

```sh
bash swift-abi.sh
```

[Swift 探针](../hosts/ios/AbiProbe.swift)通过时输出以 `PASS Swift/UniFFI` 开头。它不加载 UIKit 或 WebKit。

<a id="windows"></a>

## Windows 绑定验证

在 Windows x64 上，用 PowerShell 和 Python 3 验证同一份原生 DLL。需要 MSVC 链接器和默认 Cargo 输出路径。

```powershell
rustup run 1.100.1 cargo build --locked --lib
rustup run 1.100.1 cargo run --locked --features bindgen --bin generate -- generate -n -l swift -l python -o target/debug target/debug/hebi_ios.dll
python abi_probe.py
```

[Python 探针](../hosts/ios/abi_probe.py)通过时输出 `UniFFI ownership, source anchor, resource isolation and RGBA OK`。若无法导入 `hebi_ios`，检查 `target/debug/` 下是否同时有刚生成的 `hebi_ios.py` 和对应的 `hebi_ios.dll`。
