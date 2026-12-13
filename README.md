# Hebi

Hebi 是一个用 Rust 编写的 EPUB 和 PDF 阅读器核心库。它可以读出电子书的章节顺序和 PDF 页树，跟踪多个视图的阅读位置，并在画面显示后更新进度。应用负责提供文件、界面、存储和显示回执。

| 需求 | 当前能力 |
| --- | --- |
| 读取 EPUB 2.0.1 | 按 OPF 的 spine 翻章，读取 NCX 多级目录、同章片段和可选的 guide 引用，支持 UTF-8 和带字节序标记的 UTF-16。Web 阅读器可跳到小节并在重开时恢复。 |
| 读取 EPUB 3 | 读取目录和静态章节，还原 IDPF 混淆字体。原生后端可横竖排分页、重排并恢复选区，支持基础固定版式。阅读器禁用出版物脚本，仅[独立测试宿主](docs/epub-scripting.md)可运行指定样书。 |
| 在 Web 阅读图片章 | 显示包含单张包内位图的 SVG 封面和纯图片章节。翻章、重排和重开时区分同一资源的不同出现位置。 |
| 读取 PDF | 解析交叉引用、增量修订和页树，绘制路径、简单字体、基础图像和高亮外观，查找并定位页内文字。支持有限的 Standard R6 授权读取。 |
| 保存阅读位置和批注 | 用原生锚点恢复位置，在本地文件或 IndexedDB 中保存进度和高亮，不修改原件。 |
| 显示与刷新 | 处理连续翻页和迟到回执，绘制 RGBA8 或 Gray8 瓦片，计算灰阶或单色墨水屏的刷新区域。面板仅做过软件回放。 |

想直接打开本地文件，请运行 [Web 阅读器](docs/web-host.md#打开本地文件)。Linux Chromium、[Windows WebView2](docs/desktop-host.md) 和 [iOS 模拟器](docs/ios-host.md) 的阅读测试使用同一组 [4 本 EPUB 和 5 份 PDF](docs/m1-fixtures.md)。每端核对 20 个 EPUB 锚和 20 个 PDF 锚，并复验并发保存后重开文件的进度和高亮。详见 [M2.1 兼容性与跨宿主验收](docs/m21-acceptance.md)和 [M1 基线](docs/m1-acceptance.md)。

默认使用[兼容模式](docs/compatibility.md)，也可选择严格模式。兼容模式可处理已验证的 ZIP 标志异常、EPUB 3 版本号两侧的空白、PDF 尾部的单个 NUL，以及满足条件的单字节交叉引用偏移。EPUB 目录有坏链接时保留可用条目。Web 阅读器可从失败章节返回目录或继续翻章，详见[原书与公开样本复验](docs/epub-hosts.md)。PDF 可独立[核对原件写回资格](docs/pdf-eligibility.md)，当前阅读流程不修改原件。

当前能力限于已验证的格式和宿主。更多历史编码与异常文件恢复、高级原生排版、PDF 原件写回和签名、复杂字体与过滤器、色彩管理、扩展 DRM、脚本互操作和复杂 OCR 去重均在后续阶段。

## 快速开始

安装 [Rust 工具链](CONTRIBUTING.md#本地开发)，在 Hebi 仓库根目录创建一个临时示例应用并添加本地依赖。已有 Rust 应用可直接在其目录执行 `cargo add --path <Hebi 仓库路径>`。

```sh
cargo new --bin --edition 2024 --vcs none target/hebi-demo
cargo add --manifest-path target/hebi-demo/Cargo.toml --path .
```

将 `target/hebi-demo/src/main.rs` 替换为下方示例。这里用两个字母代表阅读位置，用整数代表像素和命中区域。提交画面后，视图会等待显示回执。

```rust
use hebi::navigation::View;

fn main() {
    let mut view = View::new(vec!["A", "B"]);
    let id = view.request().unwrap();
    assert!(view.submit(id, 255_u8, 0_usize));
    assert!(view.displayed().is_none());

    assert!(view.confirm(id));
    println!("displayed={}", view.displayed().unwrap().position);
}
```

在仓库根目录运行示例，最后一行应为 `displayed=A`。

```sh
cargo run --manifest-path target/hebi-demo/Cargo.toml
```

要打开真实文件，请看[读取一本书的结构](docs/core.md#读取一本书的结构)。

## 按任务查阅

| 想做什么 | 文档 |
| --- | --- |
| 接入解析器、保存和恢复位置 | [核心库接入](docs/core.md) · [格式支持与读取限制](docs/architecture-reference.md) |
| 处理旧版 EPUB 和阅读故障 | [编码与媒体别名](docs/epub-legacy.md) · [图片章与重开](docs/epub-images.md) · [目录与失败章节](docs/compatibility.md#epub-目录和局部故障) |
| 显示 EPUB 章节和选区 | [静态章节与 IDPF 字体](docs/epub-static.md) · [CFI 与选区](docs/epub-cfi.md) · [原生文字行](docs/epub-lines.md) · [分页与固定版式](docs/epub-pages.md) |
| 读取和绘制 PDF | [文本与结构](docs/pdf-text.md) · [路径、图像和批注外观](docs/pdf-graphics.md) · [字体](docs/pdf-fonts.md) · [字形与页内查找](docs/pdf-glyphs.md) · [Standard R6 授权](docs/pdf-standard.md) · [修订链与恢复对照](docs/pdf-recovery.md) |
| 在扫描页和混合页查找、定位与高亮文字 | [Ubuntu x86-64 离线英文 OCR](docs/desktop-ocr.md) |
| 保存阅读进度和高亮 | [阅读会话](docs/navigation.md) · [进度与批注存储](docs/sidecar.md) |
| 处理连续翻页、命中测试和刷新超时 | [多视图导航与帧提交](docs/navigation.md) · [墨水屏刷新](docs/eink.md) |
| 准备像素缓冲或绘制路径 | [CPU 参考绘制](docs/cpu-raster.md) |
| 运行宿主示例 | [Web](docs/web-host.md) · [Windows 桌面](docs/desktop-host.md) · [iOS](docs/ios-host.md) |
| 了解会话、视图与宿主的职责 | [架构设计](docs/architecture.md) |
| 从源码构建、运行测试或修改文档 | [贡献指南](CONTRIBUTING.md) |
