# 无 WebView 的 EPUB 文字行

拿到[静态章节](epub-static.md)后，用 [`epub::lines::layout`](../src/epub/lines.rs) 生成文字行，再把同一份结果交给 CPU 绘制和命中测试。它只读当前挂载的 XHTML、正文源路径和资源，不访问网络、系统字体或原始压缩包，也不接收 PDF 字形。

## 从章节到屏幕坐标

1. 在执行器调用 `layout(chapter, options, &cancel)`。`Options::default()` 使用 600×800、16 px 正文。宽高须在 `(0, 1_000_000]`，字号在 `[1, 1024]`。有中日文正文时，向 `options.fallback` 提供有权使用、覆盖相应字符的 TrueType 字体字节。内置的 [Liberation Sans Regular](../assets/fonts/LiberationSans-LICENSE.txt) 不覆盖中日文。
2. `Lines.lines` 按阅读顺序给出每行的 `mode`、`bounds` 和 `clusters`。左上角为原点，向右、向下为正。`horizontal-tb` 沿宽度换行，从上向下排；`vertical-rl`、`vertical-lr` 沿高度换列，分别从右边、左边开始。局部模式改变时，在前一组行下方开始新组。`Chapter.progression` 和跨页槽位不参与计算。
3. 按[CPU 表面契约](cpu-raster.md)预留并初始化 `Gray8` 或 `Rgba8` 表面，例如白底。调用 `result.draw(&mut surface, [0..width, 0..height], &cancel)`；这里 `width`、`height` 是设备画布的 `u32` 像素数。一个布局像素对应一个设备像素，分瓦片时用全局剪裁坐标。出错或取消时丢弃表面；交付前仍须复核挂载、授权和代次。
4. `result.hit_test([x, y])` 返回文字簇或 `None`。像素中心是 `[x + 0.5, y + 0.5]`。优先命中包含空格的半开排版框，公共边归右方或下方；框外再查字形伸出的墨迹包围盒，不逐像素判断轮廓内部。`cluster.source` 是左闭右开区间：两端各有原始 `html` 下的 `path` 和**文本节点内 UTF-16 码元**偏移 `utf16`。两端可跨行内节点；需同时保留 `result.occurrence` 和 `result.path`。字号或行长改变时重新布局，不把旧像素坐标当锚点。

宽高不是分页边界。行可超出表面，向左延伸的列可出现负坐标。该接口不拆页、不做 FXL 合成、缩放、选区持久化或 CFI 编码。

## 支持的样式和字体

- [样式提取](../src/epub/lines/style.rs)读取头部 `style`、挂载的 `text/css` 和行内声明。支持标签、`*`、类、ID 及其简单组合和逗号列表，按优先级、声明顺序、行内样式和 `!important` 层叠。处理常见块元素、`br`、`display: block/inline/none`、`font-family`、`font-size`（px、em、%）、粗体和斜体选面、`#RGB`/`#RRGGBB` 文字色。普通空白合并，行首尾折叠空白不产生命中框。没有完整 CSS 盒模型、预格式空白、复杂选择器、双向重排、注音或图片排版。
- `writing-mode` 和 `text-orientation` 接受静态章节保留的前缀形式。竖排 `mixed` 按扩展字素首字符的 Unicode 竖排属性确定朝向，U/Tu 直立、R/Tr 顺时针转 90°；`upright` 全部直立，`sideways` 和 `sideways-right` 全部侧转。直立时按从上到下塑形，使用可用的竖排字形和度量；侧转时水平塑形后旋转整个字形。横排不旋转。
- [字体选择和塑形](../src/epub/lines/shape.rs)只通过 `@font-face` 的挂载 URL 取字体，检查实际 `cmap`、`hmtx` 和 `glyf` 表，而非文件后缀。当前只绘制 TrueType 轮廓，不解码 CFF/CFF2、WOFF/WOFF2，不合成粗斜体。每个字素依次尝试声明的字体族、内置字体、宿主备用字体。`cluster.font` 标出实际来源，`substitution` 说明首选未用的原因：`UnavailableFamily`、`UnsupportedFont` 或 `MissingGlyph`。即使替代成功也保留原因；`missing` 为真表示最终仍缺字，原文区间不被替换字符覆盖。已选字体的轮廓损坏会报 `InvalidFont`。
- `rustybuzz` 的字形编号、偏移和推进量决定位置和换行。相同选面、字号、颜色和朝向的字素成组塑形；一批最多 512 个字素，不跨批做字距调整。`Glyph.transform` 从字体设计坐标映射到布局坐标，`ink` 为空表示无轮廓。优先按 Unicode 换行机会断行，太长时在塑形簇之间断开，不重新塑形行边界；行长比一个簇还窄时，整簇单独成行。

`Limits::default()` 对每章允许 65,536 个正文 Unicode 标量（含折叠前空白和隐藏文字）、65,536 个输出字形、8,192 行和 524,288 条轮廓命令，缓存命中也计绘制量。另限 XHTML 4 MiB、头部引用的样式合计 256 KiB、4,096 个选择器、32 个选面声明、备用和声明字体合计 32 MiB、单字素 64 个标量。超限返回 `LimitExceeded`，不交付半章。这些是工作量限制，不是进程峰值内存或耗时承诺。

## 复验

从仓库根目录执行 `cargo test --locked --test epub_lines`。离线用例核对 `AV` 字距、宽窄字换行、跨节点组合字符、缺字、文字朝向、竖排 GSUB、像素裁剪、命中边界、取消和预算。[测试源码](../tests/epub_lines.rs)中另外两项需要真实 W3C 章节。按[主样例说明](m1-fixtures.md)导入 EPUB 语料，设置 `HEBI_EPUB_EXAMPLES` 指向打包目录，运行 `cargo test --locked --test epub_lines -- --include-ignored`。也可直接在临时目录打包并运行：

```sh
python -B - <<'PY'
import os, pathlib, subprocess, tempfile
from scripts.verify_m0 import EPUB, package
with tempfile.TemporaryDirectory() as tmp:
    for name in ('pkg-spine-progression_rtl', 'css-epub-writing-mode',
                 'css-epub-text-orientation', 'cnt-css-fonts_ot'):
        package(EPUB / name, pathlib.Path(tmp) / (name + '.epub'))
    subprocess.run(['cargo', 'test', '--locked', '--test', 'epub_lines', '--', '--include-ignored'],
                   env=dict(os.environ, HEBI_EPUB_EXAMPLES=tmp), check=True)
PY
```

真实章节检查 RTL 四项仍横排、三个前缀模式的行列起点，以及四段「テ」「T」的八个墨迹命中。字体样例列表行 50 个簇都应来自 `EPUB/fonts/FrankyToys.otf`，不发生替代。32 px 下 `T` 的编号为 55，`Th` 首字推进量为 `(1116 − 65) / 64` 像素；测试还核对由原始二次曲线独立算出的五条扫描线及三个单词的源位置。这不是宿主分页或整书显示验收。

### 可分发的中日文测试字体

[`NotoSansJP-test.ttf`](../tests/fixtures/cjk/NotoSansJP-test.ttf) 是 8,260 字节的测试子集，不随库加载。取自 [Google Fonts 的 Noto Sans JP](https://github.com/google/fonts/tree/main/ofl/notosansjp)，原始 `NotoSansJP[wght].ttf` 的 SHA-256 为 `c2f3b4d463500a2ddcd3849cded1fceeb9fd6d1c32e6cbecd568453ba50fc68f`，版权与授权见 [SIL OFL 1.1](../tests/fixtures/cjk/OFL.txt)。如需重建，把原件放到空目录并改名为 `NotoSansJP.ttf`，用 fontTools 4.69.1 执行：

```sh
export SOURCE_DATE_EPOCH=1797091781
pyftsubset NotoSansJP.ttf --text='これはテストです。中文日本語漢字国、。（）' --layout-features=vert,vrt2 --no-hinting --output-file=small.ttf
fonttools varLib.instancer small.ttf wght=400 --output=NotoSansJP-test.ttf
```
