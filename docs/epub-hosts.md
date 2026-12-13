# EPUB 2 原件与宿主复验

[PS-279](https://linear.app/kakenhe/issue/PS-279) 使用本地软件设计类样书的原始 EPUB 2。未重新打包、转换或改写书籍。先独立读取 OPF 与 NCX，确认有 32 个线性条目、157 个原始节点，第一项指向包内不存在的文件，另外 156 项都指向阅读顺序中的文件。封面和封底均无正文。原件只在本地测试，测试前后比对整文件摘要。原件、文件名、摘要、正文和阅读记录均不随项目交付。

## 实测范围

2026-12-13，在 Git `d20ce5b` 上合入本轮改动。使用 Docker Linux x86-64、Rust 1.100.1、Python 3.11.2、Node.js 24.22.2。浏览器为 Chromium Headless Shell 156.0.8078.4，视口 1120 × 780，release WASM 摘要前缀 `7ff6ee83c26c`。[公开样本、上游参考和版本](epub-upstream.md)另列。Web 与桌面读取器使用本地公开文档模式。iOS 适配器使用示例的受保护会话和模拟有效租约，允许读取、复制、索引和批注。

| 宿主 | 目录与阅读顺序 | 翻章、字号、高亮和进度 |
| --- | --- | --- |
| Web 阅读器 | 兼容模式保留 156 个有效节点。逐一核对顺序、标签、层级和目标，点击成功 156/156，其中 125 个片段定位到可见正文。独立补列的封面入口也可用 | 顺序读取 32/32，确认首尾图片有解码尺寸并进入视口。从末项回退成功。重开 4 次，分别恢复封面、封底、章内小节和带高亮的正文。字号从 23 px 调到 25 px 后，同一选区仍有可见范围 |
| iOS Rust 适配器 | 通过 `ReadingSession` 核对 32 个线性条目，逐项检查出现序号、XHTML、首尾图像资源与中间 30 章的可选文字 | 模拟显示确认，逐帧释放租约。两次重开分别恢复封底与正文，重新进入正文时返回已存高亮。改变布局宽度不计作 WKWebView 字号测试 |
| Desktop Rust 适配器 | 通过实际桌面 ABI 核对 32 个线性条目及出现序号，逐章请求 XHTML 和资源，验证首尾图片和中间 30 章的可选文字 | 模拟显示确认、切章和两次重开，恢复封底、正文与已存高亮，关闭后未持有句柄。改变 scale 参数不计作 WebView2 字号测试 |

原生适配器各自还通过了 `valid`、`lost-cover` 和 `legacy-zip` 三本公开对照的同一流程。它们按 spine 显示每项的首个目录标题，未提供 Web 的完整 NCX 小节界面。本机未运行 iOS 模拟器、WKWebView、Windows WinForms 或 WebView2。原生控件、图像实际绘制、字号变化、选择手势和高亮像素均需在相应平台复验。

## 发现与处理

- **目录标志**。严格模式在首个 Stored 成员的 `0x0816` 标志处拒绝原件。兼容模式原先也在探测阶段失败，原因是两个显式目录本身使用了相同的异常 Deflate 标志。现在仅在目录名以斜杠结尾、压缩长度为 2、原长与 CRC 均为零时继续。要求匹配的本地头、无额外间隔，完整载荷须为 `03 00`。在打开时核对后记录恢复，目录不进入资源表。另有[损坏载荷、头冲突和预算反例](../tests/epub/flags.rs)。
- **图片进度**。两端适配器原先寻找首个非空白字符，在纯图封面失败。现在[章节起点](../src/epub/cfi.rs)使用现有的 itemref 锚点，保留真实资源及出现序号。宿主确认前检查图像是否加载并进入视口。没有给图片添加隐藏文字。
- **字号**。原件的相对字号规则优先于 Web 默认样式，曾出现控件已变而选区计算字号不变的情况。可重排正文现在以用户字号为基准，保留子元素的相对比例。原件选区实测从约 38.3 px 变成 41.7 px，刷新后恢复高亮。固定版式保持原有策略。

## 复跑

在仓库根目录执行[公开复验](epub-upstream.md#离线复验)后，可单独运行下列两个 Rust 适配器测试。它们使用独立的临时 sidecar，成功后清理。使用私人原件时将临时目录放在仅本次测试可访问的区域，退出时清理。

```sh
python3 -B scripts/epub_samples.py target/epub-controls
for file in "$PWD"/target/epub-controls/*.epub; do
    export HEBI_EPUB_32="$file"
    cargo test --locked --example desktop_probe epub_order_and_resume -- --ignored || exit
    cargo test --locked --manifest-path hosts/ios/Cargo.toml --test epub -- --ignored || exit
done
```

本地原件另设 `HEBI_EPUB_LOCAL` 为完整路径。运行 `python3 -B scripts/verify_epub_upstream.py --local`，并将 `HEBI_EPUB_32` 指向同一原件，分别再次执行上述两条 cargo 命令。两套原生界面按 [iOS 示例](ios-host.md)和[桌面示例](desktop-host.md)分别检查，记录所用设备、渲染器及真实显示结果。
