# PDF 单页字形、查找与选区恢复

使用同一份 `Bootstrap` 和从其页树取得的 `Page`，一次生成可重画的页面任务和独立文本层。两者都来自当前修订的内容流，不扫描文件中已被替换的流，也不靠截图或 OCR 反推文字。

## 从页面到点击

下面假设已取得 `pdf`、`page`、取消令牌 `cancel` 和初始化为白底的 `surface`。示例针对已获提取许可的公开文档，`local` 是瓦片内的设备像素坐标。

```rust
use hebi::pdf::graphics::{Viewport, glyphs::Extraction};

let (list, layer) = pdf.glyphs(&page, Extraction::Allowed, &cancel)?;
let view = Viewport::new(&page, 1.5, 2.0)?;
list.render_paths(&mut surface, &view, &cancel)?;
let user = view.to_user(local, surface.origin());
if let Some(i) = layer.hit_test(user) {
    let glyph = &layer.glyphs()[i];
    let outline = glyph.quad.map(|p| view.to_tile(p, surface.origin()));
    let selected = layer.text(i..i + 1);
}
```

已有同一页面、同一快照的原始 `DisplayList` 时，改用 `list.layout_text(&pdf, &page, extraction, &cancel)?`，不再调用 `pdf.glyphs`。它消费原列表，仅把 `Text` 换成对应位置的路径任务；保留其他任务、流引用、运算符偏移、颜色、裁剪和 Form 调用顺序。不要对已经展开过的列表再次展开。

`render_paths` 用于[路径绘制](pdf-graphics.md)，包括所有图层，不解码图片。如需默认图层可见性、图片和批注外观，将已展开的 `list` 交给 `pdf.prepare_page(&page, list, &cancel)?`，再用返回值的 `render` 方法绘制各瓦片。

**提取许可必须显式传入。** `Extraction::Denied` 仍生成供绘制使用的轮廓，但文本层为空，不返回字形、原文、搜索结果、点击或带上下文的定位记录。`Allowed` 是可信调用方的决定，不是授权凭证。对于[受保护的 PDF](pdf-standard.md)，只在 `LicensedPdf::decode` 内计算，按实际用途检查 `Copy`、`Index` 等权限，并在提交时复核当前租约及目的地。仅有 `Read` 时传 `Denied`，只向显示端交付像素，不能外发任务表、资源字典或原始流；撤权后清除缓存和副本。

## 查找与持久化

- `layer.glyphs()` 按页面显示运算符的执行顺序排列。`text`、`search`、`locator` 和 `range` 使用**页面字形下标**的左闭右开区间，不是 UTF-8 字节、UTF-16 码元或字体内部编号。`text` 对空区间和越界返回 `None`。
- `layer.search("HelloWorld")` 对查询和原文都忽略 U+0020，区分大小写，返回不重叠的匹配。结果从首个匹配字形到最后一个匹配字形之后，包括中间原有空格。空查询和全空格查询无结果。不会因 `TJ` 数值、换行或分段自动插入字符，也不按视觉位置重排。
- `layer.locator(identity, range)` 对有效非空区间生成 [Locator](../src/locator.rs)。起点含页对象、流对象及代次、首字形 `index` 和全部选区四边形；终点记录末字形所在流与 `index + 1`。下标从零开始，按流和可选 MCID 分别计数，同页重复调用同一 Form 时继续计数。已有的 MCID 作用域和结构引用随端点保存。上下文保留选中原文和前后各至多 16 个字形。用 `encode()` 保存，遵守记录大小上限。
- 重开后用 `Locator::decode` 读记录，核实文档及稳定修订，用新页面生成的 `layer.range(&saved.anchor)` 验证端点、页、流和原四边形。用当前身份和返回的范围重建候选，再经 `saved.resolve(&identity, [&candidate])` 确认 `Exact`。核验失败不能直接复用旧坐标。本接口不跨版本搜索候选。重新投影时逐个将 `layer.glyphs()[range]` 中各字形的 `quad` 顶点传给新视口的 `to_tile`；不要把设备坐标写回锚点。

## 几何与支持范围

[排版器](../src/pdf/graphics/glyphs/layout.rs)在 `BT` 重置文字矩阵和行矩阵，`ET` 结束文字对象。`Tm` 同时替换两者；`Td`、`TD`、`T*` 从行矩阵定位。文字对象内的 `q/Q` 同时保存和恢复两套矩阵，不能与 `BT/ET` 交叉嵌套，见 [ISO 32000-2 §9.4.1 勘误](https://github.com/pdf-association/pdf-issues/issues/368)。

`Tf` 选取当前资源字典的[简单字体](pdf-fonts.md)。`Tj`、`TJ`、`'`、`"` 使用解除 PDF 语法转义后的单字节字码。`TL` 设置行距，`Ts` 改变基线高度。设字号为 `s`，水平缩放为 `h = Tz / 100`：

- 每字形推进 `(width / 1000 × s + Tc + 词距) × h`，只有原字码为 32 时词距才取 `Tw`。`width` 是 PDF 给定的千分之一单位宽度，包括零宽和缺字宽度，不以字体程序的固有宽度覆盖。`TJ` 的数值 `n` 额外推进 `−n / 1000 × s × h`，不占字形下标。
- `origin` 是包含升降量的基线原点；`quad` 是按 PDF 宽度和描述符 `Descent/Ascent` 构造的字格，不是墨迹包围盒。缺少这对度量时 Helvetica 取 `−207/718`，其他字体取 `−200/800`。按局部左下、右下、右上、左上排列，再经字号、水平缩放、升降量、文字矩阵和 CTM 变到页面默认用户空间。`hit_test` 反序检查实际平行四边形，零面积字格不可点中。它不测试路径裁剪、后续遮挡或墨迹透明度。
- `Tr` 支持 0 填充、1 描边、2 填充后描边、3 不着墨。模式 3 的文字仍可提取；默认隐藏的可选内容不进入文本层。文字裁剪模式 4–7 返回 `Unsupported`。
- [字体映射](../src/pdf/font.rs)从编码和 `Differences` 的字形名取得单个 Unicode 标量。`.notdef` 对应 `missing = true`；缺字、无法解释的字形名、只有内置字码的 TrueType 和声明了未支持的 `ToUnicode` CMap 时 `unicode = None`，原文用 U+FFFD 占一格，查找不能跨越该格。此处不处理复合字体、复杂 CMap、结构树替代文本或整书索引。

每页最多处理 `min(pdf::Limits.entries, 65536)` 个字形、16 个字体资源、262144 条缓存轮廓及描边变换命令、65536 个输出任务。还有独立的字体、内容流和光栅化限制。解析或排版取消、超限或失败时不返回部分结果；绘制失败需丢弃已写入的瓦片。

## 复验

在仓库根目录用固定工具链执行第一条命令。第二条还需要按[样例与授权说明](m1-fixtures.md)放置 PDF Association 原件。

```sh
cargo test --locked --test pdf_glyphs
HEBI_PDF_EXAMPLES="$PWD/knowledge/data_room/raw/pdf/pdf20examples" cargo test --locked --test pdf_glyphs -- --include-ignored
```

[测试](../tests/pdf_glyphs.rs)用内存 PDF 核对独立 `TJ` 数值、跨流定位、嵌入 TrueType、缺失映射、拒绝提取、Form 资源切换及绘制顺序。四个旋转方向逐像素比较跨字形的相邻瓦片和合并区域，并在两侧反查同一字形。

外部测试对照[原件摘要、位置和原文](../scripts/m1.json)，三份文件均取页对象 `4 0 R` 的 `6 0 R` 流：

| 文件 | 复验结果 |
|---|---|
| Simple | 流 5 的图形先画。`HelloWorld` 回指 `0..11` 的 `Hello World`；零宽空格仍占一格，W 原点为 `(154.672, 100)`。 |
| offset | `This is a PDF 2.0 document` 中 `PDF 2.0` 为 `10..17`，P 原点为 `(196.024, 100)`。 |
| incremental | 只取最新的 `PDF 2.0 Words Have Spacing`；`Have` 命中一次，`Need` 零次。 |

另用 `pdf20-utf8-test.pdf` 检查流 15 中 MCID 0、1、2 的字形范围和基线，并确认文字展开后保留图片 19、Form 17 和 Form 18 的调用顺序。
