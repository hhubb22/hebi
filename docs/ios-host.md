# PS-214 · iOS 宿主可行性原型

[宿主目录](../hosts/ios/) 的独立 Cargo 包依赖仓库根目录的 Hebi，并用 UniFFI 生成 Swift 绑定。它单独编译，根目录的 WASM 构建不会引入 UniFFI。

## 已验证

Windows x64，Rust 1.100.1，UniFFI 0.31.0。Rust 测试、Clippy 和 Swift 绑定生成通过。生成的 Python 绑定实际加载同一份本机 DLL，验证以下行为。

- 固定示例资源仅允许精确地址，跨来源请求和额外查询参数被拒绝。
- Rust 返回元素 ID 和 UTF-16 半开区间，定位到原文的 `anchor`。
- Hebi CPU 绘制输出 2 × 2 RGBA8，stride 为 8。宿主持有一帧时拒绝下一帧，旧回执不能释放新帧。
- 关闭后拒绝新工作，迟到的归还只能成功一次。销毁句柄后，已复制的像素仍归宿主持有。

在 `hosts/ios` 下使用 PowerShell 复现。需要 Python 3。

```powershell
rustup run 1.100.1 cargo fmt --all -- --check
rustup run 1.100.1 cargo clippy --locked --all-targets -- -D warnings
rustup run 1.100.1 cargo test --locked
rustup run 1.100.1 cargo build --locked --lib
rustup run 1.100.1 cargo run --locked --features bindgen --bin generate -- generate -n -l swift -l python -o target/debug target/debug/hebi_ios.dll
python abi_probe.py
```

## Swift 跨语言验证

在 WSL Ubuntu 24.04 上通过临时 Swift 6.1.2 和 Rust 1.100.1 工具链构建 Linux 动态库，并编译运行 [Swift 探针](../hosts/ios/AbiProbe.swift)。实测使用前一步从 Windows DLL 生成的同版 Swift 绑定，设置 HEBI_SWIFT_BINDINGS 指向绑定的绝对目录。资源白名单、UTF-16 端点、原始像素、关闭及迟到释放检查均通过。未设置变量时脚本会从当前宿主库生成绑定，该自动生成路径本次未在 Linux 复测。

在 hosts/ios 目录下使用安装了 Rust 和 Swift 的 Linux 或 macOS 环境复现。

~~~sh
bash swift-abi.sh
~~~

## iOS 模拟器验收

Windows 和 Linux 上的 ABI 探针不覆盖 UIKit 和 WebKit。[iOS Simulator 工作流](../.github/workflows/ios.yml) 在 macOS 上选择可用的 iPhone，由 Xcode 启动并运行测试。验收时查看对应提交的 `ios-chapter-tests` 制品，其中的 `ChapterTests.xcresult` 可用 Xcode 打开。工作流从结果包导出 `tests.json`，逐项检查以下用例是否通过，日志和结果保留 14 天。

- `testSchemeAndAnchor` 通过自定义协议加载章节，核对 DOM Range 文本、非空矩形和 2 × 2 RGBA 像素。
- `testCloseWhileWorking` 检查关闭后 0.5 秒内没有迟到的显示回调，并确认视图已释放。
- `testExplicitRelease` 检查单帧租借、关闭后拒绝读取和防止重复归还。

仅使用公开离线示例，未接入受保护的 EPUB 或处理后台许可到期。

在装有 Xcode、XcodeGen（`brew install xcodegen`）和 iOS 16 以上模拟器的 Mac 上进入 `hosts/ios`。用 `xcrun simctl list devices available` 选择已安装的模拟器，替换下方 UDID。Apple Silicon 使用 `aarch64-apple-ios-sim`，Intel 使用 `x86_64-apple-ios`。

```sh
rustup target add aarch64-apple-ios-sim
SIMULATOR_ID='<UDID>' bash simulator.sh
```

脚本从 Mac 动态库生成 Swift 代码、C 头文件和模块映射，再为模拟器构建同一锁文件的 Rust 静态库。XcodeGen 根据 `Harness/project.yml` 生成最小 UIKit 应用，XCTest 在应用进程中加载本地 HebiHost 包，章节视图挂在实际窗口中。生成物由 Git 忽略。

`ChapterView` 用主线程管理非持久 WKWebView，正文脚本默认关闭。协议处理器只在工作队列获取资源，任务停止后不再调用 WebKit。几何查询在独立的客户端脚本环境内创建 DOM Range，返回 CSS 视口像素。重排后应重新查询。CPU 帧经后台队列生成、主线程同步提交，并在回调结束时显式归还租借，视图销毁后丢弃迟到结果。调用方在卸载视图时必须调用 `close()`。生成的 Swift 包装对象在析构时释放 Rust 句柄。
