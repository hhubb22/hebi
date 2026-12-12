# Hebi

Hebi 是一个用 Rust 编写的 EPUB 和 PDF 阅读器核心库。它可以读出电子书的章节顺序和 PDF 页树，跟踪多个视图的阅读位置，并在画面显示后更新进度。应用负责提供文件、界面、存储和显示回执。

| 需求 | 当前能力 |
| --- | --- |
| 读取 EPUB 3 | 打开容器，查询资源清单、阅读顺序和目录。章节排版由宿主提供。 |
| 读取 PDF | 解析交叉引用、增量修订和页树，读取页面尺寸与旋转角度。暂不提供解密、整页成像或文件写回。 |
| 保存阅读位置 | 编解码 EPUB 和 PDF 原生锚点，在宿主提供的候选中恢复位置。 |
| 显示与刷新 | 处理连续翻页和迟到回执，绘制 RGBA8 或 Gray8 多边形，计算单色墨水屏的刷新区域。 |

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
| 处理连续翻页、命中测试和刷新超时 | [多视图导航与帧提交](docs/navigation.md) · [墨水屏刷新](docs/eink.md) |
| 准备像素缓冲或绘制多边形 | [CPU 参考绘制](docs/cpu-raster.md) |
| 运行宿主示例 | [Web](docs/web-host.md) · [Windows 桌面](docs/desktop-host.md) · [iOS](docs/ios-host.md) |
| 了解会话、视图与宿主的职责 | [架构设计](docs/architecture.md) |
| 从源码构建、运行测试或修改文档 | [贡献指南](CONTRIBUTING.md) |
