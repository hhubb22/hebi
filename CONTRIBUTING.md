# 参与 Hebi 开发

## 本地开发

安装 rustup 和宿主链接器。样例校验还需要 Python 3.10+。Windows 使用 MSVC 工具链，需要 C++ 构建工具和 Windows SDK。若找不到 `link.exe`，检查这些组件后在开发者 PowerShell 中重试。

[工具链配置](rust-toolchain.toml)固定 Rust 1.100.1、rustfmt、Clippy 和 `wasm32-unknown-unknown` 标准库。首次构建需要下载未缓存的工具链和依赖。以下命令均在仓库根目录运行。

```sh
cargo build --locked
cargo test --locked
```

默认测试不需要外部书籍。每组测试应显示 `test result: ok`。标记为 `ignored` 的外部样例测试需另行准备输入。运行 `cargo doc --locked --lib --no-deps` 可从[公开模块](src/lib.rs)生成 API 文档，打开命令输出的 `hebi/index.html`。

<a id="ci"></a>

## 提交前检查

[Rust CI](.github/workflows/ci.yml) 在 Windows 和 Linux 上对根目录的 [`hebi` 包](Cargo.toml)执行以下检查。

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked
python -B scripts/test_verify_m1.py
cargo build --locked --lib --target wasm32-unknown-unknown
```

最后一步只交叉编译库。实际运行宿主示例请看 [Web](docs/web-host.md)、[Windows](docs/desktop-host.md) 和 [iOS](docs/ios-host.md) 指南。[iOS 适配器](hosts/ios/Cargo.toml)是独立的 Cargo 包，根目录的测试不会执行它的用例。[模拟器工作流](.github/workflows/ios.yml)另行运行 XCTest。

## 按改动选择测试

| 改动范围 | 在根目录运行 |
| --- | --- |
| 打开、取消与权限 | `cargo test --locked --lib --test source --test budget --test access` |
| 容器、页树和定位 | `cargo test --locked --lib --test epub --test pdf --test pages --test locator` |
| 兼容模式、诊断和回归样例 | `cargo test --locked --test compat --test epub --test reading`，再按[兼容性复验](docs/compatibility.md#replay)构建 Web 阅读器并核对两种模式。Linux CI 使用合成输入。 |
| 视图与设备回执 | `cargo test --locked --test navigation --test presentation` |
| 像素和刷新区域 | `cargo test --locked --test raster --test eink --test eink_replay -- --show-output`；[软件面板回放](docs/eink.md)另有 release 计量入口。 |
| EPUB 原生分页和 PDF 页面合成 | `cargo test --locked --test epub_pages --test pdf_glyphs --test pdf_appearances` |
| Web 阅读与重开 | 构建 [Web 阅读器](docs/web-host.md#打开本地文件)，按[浏览器复验](docs/web-host.md#浏览器复验)运行自带对照、9 份外部样例和 [翻页与保存竞态](docs/sidecar.md#web-翻页与保存竞态回放)。 |
| 离线 OCR | [独立包的断网测试](docs/desktop-ocr.md#从仓库根目录复验)需要指定的 Ubuntu x86-64 运行时，根包不加载模型。 |

### 可选的外部样例

按[离线样例说明](docs/m1-fixtures.md)准备原件，执行 `python -B scripts/verify_m0.py`。脚本会打包 EPUB 并运行全部 Rust 测试，包括外部对照。若已有打包好的样例，也可设置以下两个环境变量后执行 `cargo test --locked -- --include-ignored`，确认没有跳过外部测试。

| 环境变量 | 目录内容 |
| --- | --- |
| `HEBI_EPUB_EXAMPLES` | [W3C 测试集](https://github.com/w3c/epub-tests/tree/3a702f311aab5b22f31fbe47aea2b845cb009f08/tests)中[打包脚本](scripts/verify_m0.py)的 `CASES` 和 `CHAPTER_CONTROLS` 各 7 本。每个目录打包为同名 `.epub`，根目录的 `mimetype` 必须最先写入且不压缩。 |
| `HEBI_PDF_EXAMPLES` | [PDF Association 样例集](https://github.com/pdf-association/pdf20examples/tree/c20f2c17bfcc4baab7cfe62e70fae64caf14d5fa)的 7 个 PDF 文件，保留原文件名。 |

## 维护文档

源码注释和 Rust 文档注释使用英文。README 和项目文档使用中文。公开行为变化时，同步更新对应的[使用指南](README.md#按任务查阅)并复跑示例。格式限制在[格式参考](docs/architecture-reference.md)维护，状态归属和设计取舍在[架构设计](docs/architecture.md)维护。

从一份干净的检出验证 README、链接和命令。示例需要额外输入时，提供读者可以取得的来源和可核对的输出。
