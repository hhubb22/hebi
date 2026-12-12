# PDF 简单字体：从字码到 CPU 轮廓

[字体接口](../src/pdf/font.rs)把内容流中的一个字节映射为一个字形。适用于横排简单字体，不做 Unicode 抽取、重新塑形或整页文本绘制。规范依据是 ISO 32000-2 §9.6、§9.9、附录 D；文档字段另见 [PDF 文本字段](pdf-text.md)。

## 读取与绘制

1. 将页或当前 Form 的资源字典、`Tf` 选中的资源名（含 `/`）传给 `pdf.simple_font(&page.resources, b"/F1", pdf::font::Limits::default(), &cancel)?`。该调用解析直接或间接资源、字体描述符、编码、宽度及字体流。锁定的文档返回 `Encrypted`；受保护文档需在获授权的读取回调中使用。
2. 查看 `font.source()`。`EmbeddedType1` 读 `/FontFile` 的二进制 Type 1 程序，`EmbeddedTrueType` 读 `/FontFile2` 的 `glyf` 轮廓。只有**未嵌入**的 `/Type1 /BaseFont /Helvetica` 才返回 `Substitute { requested: "Helvetica", actual: "LiberationSans" }`。替代字体编译进程序，不读取主机字体，不调用浏览器或系统 PDF 引擎。嵌入程序损坏时不切换到替代字体。
3. 对解除 PDF 字面量转义或十六进制表示后的每个原始字节调用 `font.glyph(code)?`，不用 `/ToUnicode` 或文本字符串的 BOM 规则。[编码映射](../src/pdf/font/encoding.rs)支持 `WinAnsiEncoding`、`MacRomanEncoding` 和编码字典的 `BaseEncoding`、`Differences`（含字形名 `#xx` 转义）。Type 1 按名称查 `CharStrings`，`id` 是从零起的声明顺序；未改编码时用程序内置编码，替代 Helvetica 用 StandardEncoding。TrueType 用 Adobe 字形名转 Unicode 查 `cmap`，优先 `(3,1)`，也可按 Mac Roman 查 `(1,0)`，未命中再查 `post`。无编码或设 Symbolic 的 TrueType 按 `(3,0)` 或 `(1,0)` 直接查字码。
4. `path` 保留字体设计单位，y 轴向上。先用 `font.font_matrix()` 映射到文本空间，再组合字号、文本矩阵和页面到设备的变换。全部非空轮廓**一次**交给 [Surface::draw_path](cpu-raster.md)，使用 `Paint::Fill(FillRule::NonZero)` 保留孔洞。空路径跳过绘制。未定义的字形返回 `missing = true` 和 `.notdef` 的索引及路径，区别于合法的空格。
5. **位移只用 `width`，不用 `design_advance`**。前者以文本空间的千分之一为单位，按原字码查 `/Widths`，范围外取描述符的 `/MissingWidth`（默认 0）。包括零宽、缺字、替代字体在内都不改写这些值。后者是设计单位的原始字体度量。旧版 Helvetica 同时省略 `FirstChar`、`LastChar` 和 `Widths` 时，按固定替代字体度量四舍五入到千分之一，并校正标准拉丁字集的 `periodcentered`、`macron`、`divide`、`plusminus`、`mu`；缺字宽度取 0。调用方按[图形操作](pdf-graphics.md)顺序处理 `TJ` 调整量、字距、词距和水平缩放等文本状态。

字体文件解码先受 `pdf::Limits` 限制；解析一次字体的属性值按 `decoded_bytes` 另作累计，重复引用重复计费。`pdf::font::Limits` 默认限制解码后每个字体程序 4 MiB（含替代字体），每字形最多返回 16,384 条路径命令，可调低。Type 1 解释器先生成自身有上限的曲线，再检查输出命令数；此处不是指令级抢占或总内存配额。TrueType 的[共享轮廓实现](../src/font.rs)还限制复合字形展开。超限返回 `Limit`，程序截断、长度不符、字形解释中止或非法路径返回 `Invalid`，不交付局部路径。缺失或错误的对象引用沿用 PDF 对象层错误。Type 0/CID、复杂 CMap、Type 3、`FontFile3`、MacExpert 等未支持分支返回 `Unsupported`。

## 复现与独立预期

在仓库根目录使用[固定工具链](../rust-toolchain.toml)和 Node.js（实测 24.22.2）。[探针](../examples/pdf_font_probe.rs)在内存中构建[带继承资源的 PDF](../examples/pdf_font_probe/fixture.rs)，同时测试两种嵌入字体和未嵌入的 Helvetica。无需下载书籍、安装字体或启动浏览器。

```sh
cargo test --locked --test pdf_fonts
cargo run --locked --example pdf_font_probe
cargo build --locked --target wasm32-unknown-unknown --example pdf_font_probe
node -e 'const fs = require("node:fs"); const m = new WebAssembly.Module(fs.readFileSync("target/wasm32-unknown-unknown/debug/examples/pdf_font_probe.wasm")); if (WebAssembly.Module.imports(m).length) throw Error("unexpected imports"); const crc = new WebAssembly.Instance(m).exports.pdf_font_probe() >>> 0; console.log(crc.toString(16).padStart(8, "0"))'
```

Linux x86-64 原生与无宿主导入的 WASM 均输出 `7d21cb03`。这是按字体顺序对字码 `41 42 43 80 E9`（十六进制）的字形索引、缺字标志、PDF 宽度、设计前进量及各自一幅 64×64 Gray8 的 O 字形计算的 CRC32。它用于比较目标平台，不充当字形正确性的预期。

[集成测试](../tests/pdf_fonts.rs)的独立向量来自 FontTools 4.69.1：对随附的 PFB 用 `T1Font.getGlyphSet()` 的声明顺序，对 TTF 用 `TTFont.getGlyphID()` 和 `hmtx`，分别用 `RecordingPen` 记录路径。测试时不依赖 Python。编码表以 PDF 附录 D 为准，夹具特意将字码 65、66、67 改为 `/O`、`/space`、`/uniE001`，提供不同于字体固有度量的宽度 `[501.5 0 401]`。码 68 在范围外取 239；不计字距等调整时，这四个字码在字号 20 下合计前进 `22.83`。

| 独立预期 | Bitstream Charter | Liberation Sans |
|---|---:|---:|
| 每 em 设计单位 | 1000 | 2048 |
| O 的索引、设计前进量 | 48、731 | 50、1593 |
| O 的起点、曲线 | (366, 688)、三次 | (1495, 711)、二次 |
| space / A / eacute 的索引 | 1 / 34 / 185 | 3 / 36 / 171 |
| uniE001 / Euro | 缺字 / 缺字 | 缺字 / 2088 |

孔洞用 `PointInsidePen(evenOdd=False)` 分别检查两套 O 轮廓，像素中心反算为 `((x + 0.5) × em / 80, (60 − y − 0.5) × em / 80)`。两者在 `(7,34)`、`(30,7)`、`(30,59)` 都有墨，中心 `(30,34)` 及孔内 `(30,12)` 留白；右侧 `(49,34)` 只有 Charter 有墨，Liberation Sans 的右笔画覆盖 `(56,34)`。

可选：按[样例说明](m1-fixtures.md)将 `HEBI_PDF_EXAMPLES` 指向 PDF Association 的 `pdf20examples` 目录，再运行 `cargo test --locked --test pdf_fonts -- --ignored`。Simple、offset、incremental 三份原件的 `/F1` 都替代 Helvetica；`FirstChar` 为 33，空格取最新描述符的 `MissingWidth`，依次为 0、278、278。它们仅验证替代与位移，不能证明嵌入字体支持。

## 来源与许可

- [CharterBT-Roman 原件](../tests/fixtures/type1/c0648bt_.pfb)来自 X.Org `font-bitstream-type1`（Debian `xfonts-scalable` 1:1.0.3-1.3），SHA-256 `8ac5bad34cad9b59b087eebfaf9087c16901b0761f7f9cc538f2f65567fc3959`。只用于测试和探针。Bitstream 允许复制、修改和再分发，须保留[原始通知及商标声明](../tests/fixtures/type1/LICENSE.txt)。BITSTREAM CHARTER 是 Bitstream Inc. 的注册商标。封装进 PDF 时去掉 PFB 记录头，三段长度为 1492、32825、532 字节。
- [Liberation Sans Regular 2.1.5](../assets/fonts/LiberationSans-Regular.ttf)用于嵌入测试及固定替代，SHA-256 `4659bc0c58c5028dd488ec928d41d9265db43d9b669fc14ca8b0832daca7b144`。随字体分发[版权通知及 SIL OFL 1.1](../assets/fonts/LiberationSans-LICENSE.txt)。
- 按 [Cargo.lock](../Cargo.lock) 及 crate 声明，`pdfrum-type1`、`pdfrum-common` 0.6.0、`ttf-parser` 0.25.1 均为 `MIT OR Apache-2.0`。曲线与字形名依赖 `kurbo` 0.13.1、`read-fonts` 0.44.0 也可选 MIT 或 Apache-2.0；`core_maths` 0.1.1、`libm` 0.2.16 为 MIT。用 `cargo tree --locked --target wasm32-unknown-unknown -p pdfrum-type1 -p ttf-parser -e normal -f '{p} {l}'` 核对完整依赖及许可证，包括构建用宏的传递依赖。流与校验依赖见 [CPU 绘制说明](cpu-raster.md)。
