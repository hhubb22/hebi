# 图像章的显示与重开

Web 阅读器在[静态章节](epub-static.md)里显示包内位图。只含图片和排版空白的章节按章保存进度。图文混排仍按[文字位置](epub-cfi.md)保存高亮和阅读进度。

## 支持范围

- XHTML 可内嵌 SVG。spine 也可以直接引用声明为 `image/svg+xml` 的 SVG。两种情况都要求根元素为 SVG 命名空间的 `svg`，内部只有一个 `image`，只允许一个 `href` 或 `xlink:href` 指向清单列出的包内位图。阅读器输出带本次挂载 URL 的 XHTML `img`，原始 SVG 和其中的脚本都不会交给浏览器。
- `viewBox` 从 `0 0` 开始，宽高为正整数。省略时用根元素的显式宽高。图片从原点覆盖整个区域，宽高等于对应尺寸或 `100%`。默认居中等比缩放，支持 `xMidYMid meet`。根元素声明 `none` 时，显示框仍依照 viewBox 的比例生成。图片自己声明 `none` 时允许拉伸到指定比例。根元素和图片都只接收[列出的属性](../src/epub/chapter/svg.rs)。路径绘制、变换、动画、多图、脚本及其他不支持的结构返回媒体类型错误，允许使用作者提供的章节回退。普通 `img` 引用的独立 SVG 文件、完整 SVG 排版和图内坐标尚未实现。
- 位图沿用静态章节的包内资源、类型和字节预算。单边至多 16384，SVG 画布和每章位图像素总数分别限制为 16777216。所有章节均拒绝[无法确定尺寸或尺寸为零的图头](../src/epub/chapter/bitmap.rs)（图文混排章将该图片记入缺失并省略，纯图片章拒绝整章）。这项检查不覆盖解码器内存峰值或动画的累计帧数。图像章要等实际解码成功、非零图像区域与视口相交并通过可见性检查才发送显示回执。失败时不向 sidecar 写入该页进度。
- `Publication::chapter_anchor(chapter, cancel)` 只使用同一出版物的当前挂载。它从 OPF 重新核对 spine 和 itemref，生成停在该元素的 CFI，如 `epubcfi(/6/8[again])`。不进入正文、不构造文字。随附的 `EpubPoint` 采用 `ChildIndex`、空节点路径、零偏移和 `After`，保存含非线性项的零基出现序号以及实际交付的资源路径。
- 重开时只接受同一稳定修订。核对包路径、原始 itemref 及其可用的 ID 断言，再重新挂载并比对实际成员。替代章节仅保存章节位置，不把原文高亮投影到替代资源，也不允许在替代章节创建文本高亮。没有章内滚动位置、跨修订推断或图片区域批注。

## 复验记录

按 [Web 宿主指南](web-host.md#浏览器复验)准备 Playwright Core 与 Chromium，从仓库根目录执行以下命令。

```sh
cargo test --locked --test epub images::
cargo test --locked --test cfi
cargo build --locked --release --target wasm32-unknown-unknown --target-dir target --example web_reader
python3 -B scripts/verify_compat.py --browser
```

本次在 Linux x86_64、Rust 1.100.1、Node.js 24.22.2、Chromium 156.0.8078.4 上运行 release WASM，使用公开阅读权限，未启用出版物脚本或外部资源。两种模式都通过 `img-only`、`svg-wrapper`、`img-text` 和 `image-book` 的首帧协议检查。各样例 SHA-256 见[回归清单](../scripts/compat.json)。

默认模式另用[浏览器检查](../scripts/compat_browser.mjs)打开合成 EPUB 2 样书 `image-book`（SHA-256 为 `66c76a7404a622429720b4258c7415220355ce4fb18009e50d13c21f8da5096c`）。在 11 次显示中，从隔离帧截图左右两侧取样，均得到 RGB `(240, 40, 16)` 和 `(16, 96, 224)`。封面从 637 × 318.5 缩至 424 × 212 CSS 像素，比例保持 2∶1。改字号和翻章后，关闭并重开第 3 页纯图片封底和第 4 页重复封面，均恢复原出现序号。第 5 页 PNG 只含图头，解码失败后重开仍在第 4 页。返回第 2 页可见此前标记的 `Blue moon` 高亮。

[Rust 回归](../tests/epub/images.rs)另测独立 SVG、外部引用、脚本、不支持的结构与作者回退、尺寸超限、定位字段篡改、修订变化及图文源节点。未实测私人样书、iOS、Windows、无 WebView 原生绘制或受保护出版物。
