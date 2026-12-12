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

## 待验证的 iOS 路径

本次环境没有 Xcode 和 iOS 模拟器。Swift 编译器已完成 ChapterView 与 XCTest 的语法解析，尚未链接 UIKit、WebKit 或执行模拟器测试。WebKit 的自定义协议、隔离脚本环境、真实 DOM 几何、视图销毁和迟到回调仍需运行以下测试。仅使用公开离线示例，未接入受保护的 EPUB 或处理后台许可到期。

在装有 Xcode 和 iOS 16 以上模拟器的 Mac 上进入 `hosts/ios`。用 `xcrun simctl list devices available` 选择已安装的模拟器，替换下方 UDID。Apple Silicon 使用 `aarch64-apple-ios-sim`，Intel 使用 `x86_64-apple-ios`。

```sh
rustup target add aarch64-apple-ios-sim
SIMULATOR_ID='<UDID>' bash simulator.sh
```

脚本从 Mac 动态库生成 Swift 代码、C 头文件和模块映射，再为模拟器构建同一锁文件的 Rust 静态库并运行 XCTest。生成物由 Git 忽略。

`ChapterView` 用主线程管理非持久 WKWebView，正文脚本默认关闭。协议处理器只在工作队列获取资源，任务停止后不再调用 WebKit。几何查询在独立的客户端脚本环境内创建 DOM Range，返回 CSS 视口像素。重排后应重新查询。CPU 帧经后台队列生成、主线程同步提交，并在回调结束时显式归还租借，视图销毁后丢弃迟到结果。调用方在卸载视图时必须调用 `close()`。生成的 Swift 包装对象在析构时释放 Rust 句柄。
