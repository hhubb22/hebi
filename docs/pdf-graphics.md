# 把 PDF 页面、图像和原生高亮绘到 CPU 瓦片

先用同一份 `Bootstrap` 取得页面和绘制任务。在瓦片循环**外**调用一次 [`prepare_page`](../src/pdf/graphics/appearance.rs)，把可见图片和批注外观准备好。所有缩放级别和瓦片复用这个 `PreparedPage`，不再读 PDF。下面的 `extraction` 由调用方按权限选用 `graphics::glyphs::Extraction`，`surface` 是宿主准备的瓦片。

```rust
let page = pdf.page_tree(&cancel)?.page(index, &cancel)?;
let (list, text) = pdf.glyphs(&page, extraction, &cancel)?;
let prepared = pdf.prepare_page(&page, list, &cancel)?;
let view = hebi::pdf::graphics::Viewport::new(&page, scale, dpr)?;
prepared.render(&mut surface, &view, &cancel)?;
let user = view.to_user(local, surface.origin());
let popup = prepared.hit_test(user).and_then(|a| a.contents.as_ref());
```

`glyphs` 把文字原位换成路径，`text` 留给文字命中与选择。只处理图像或检查运算符时可改用 `let list = pdf.display_list(&page, &cancel)?;`；此时未展开的 `Text` 不着色。两种列表都可以交给 `prepare_page`。旧接口 `list.render_paths` 只用于诊断路径，**包括默认隐藏的图层**，不画图片和原生批注。不要先画一次路径再单独叠图，这会改变前后遮挡关系。

## 坐标、绘制与反查

1. 调用 `pdf::graphics::Viewport::new(&page, scale, dpr)`。`scale` 表示每 1/72 英寸的逻辑像素数，`dpr` 是设备像素比。例如 `scale = 1.25`、`dpr = 1.5`、页面 `/UserUnit = 1.5` 时，每个默认用户单位对应 `2.8125` 设备像素。
2. `view.size()` 给出可见区域旋转后的浮点设备宽高。按需向上取整、分块，为 [Surface](cpu-raster.md) 预留并初始化像素；用 `with_origin([x, y])` 指定瓦片左上角在整图中的整数设备坐标。`prepared.render` 不清屏，也不改写行填充。所有瓦片使用同一 `view`，不要再次平移或旋转。
3. `view.to_tile(user, surface.origin())` 把默认用户坐标映射为瓦片局部坐标；`view.to_user(local, surface.origin())` 反查。取像素中心时，局部行列索引各加 `0.5`。整页的原点为 `[0, 0]`。

[视口](../src/pdf/graphics/render.rs)先取 CropBox 与 MediaBox 的交集 `[x0,y0,x1,y1]`。下表为 PDF 点 `(x,y)` 的映射，两个分量再同乘 `UserUnit × scale × dpr`，最后减去瓦片原点。设备坐标向右、向下递增。

| 顺时针旋转 | 横坐标 | 纵坐标 |
|---|---|---|
| 0° | `x - x0` | `y1 - y` |
| 90° | `y - y0` | `x - x0` |
| 180° | `x1 - x` | `y - y0` |
| 270° | `y1 - y` | `x1 - x` |

## 解释顺序与限制

`list.tasks()` 按调用顺序返回任务。`stream` 和 `offset` 指向解码流及其中的运算符字节位置。`state.ctm` 从局部用户空间映到页面默认用户空间；绘制时用 `view.transform().concat(state.ctm)`。`state.resources` 是当前资源字典的 PDF 原始语法，内部引用仍需在原文档解析。裁剪依赖前序任务，不能只取单个绘制任务跳过前文。

- `/Contents` 数组共用操作数栈、路径、图形状态和文字对象。流边界可以分隔操作数和运算符，但不能切开一个词法对象。`q/Q` 保存和恢复 CTM、线型、颜色及裁剪。`cm` 的局部变换先作用，再用原 CTM 映射。
- `m l c v y h re` 构造路径，`S s f F f* B B* b b* n` 结束路径。组合画法先填充后描边。`W/W*` 在当前路径结束并完成绘制后才与原裁剪区域求交；支持非零绕数、奇偶规则和非矩形边界。
- `w d` 在用户空间指定宽度、虚线和相位。`0 w` 使用一设备像素的发丝线，虚线仍按用户单位量取。端点平截、斜接比上限为 10。`G/g`、`RG/rg` 或 `CS/cs` 加 `SC/sc`、`SCN/scn` 支持 DeviceGray、DeviceRGB，描边和填充独立；颜色分量先限制到 `[0,1]`，再换算为 8 位通道。不做 ICC 转换。
- `Do` 在当前资源字典解析 XObject。Form 调用在 `BeginForm` 和 `EndForm` 之间展开，叠加 Matrix、裁剪至 BBox，有独立状态栈。若有 Resources，则替换调用者字典，缺项不回退；缺省时沿用调用者字典。
- [图层与标记](../src/pdf/graphics/content.rs)：`state.visible` 依据 `/OCProperties /D` 的 `/BaseState`（默认开）、`/ON`、`/OFF` 计算。支持 XObject、批注的 `/OC` 和 `/OC` 标记的 OCG、OCMD（`AnyOn`、`AllOn`、`AnyOff`、`AllOff`）；不处理 `/AS` 自动配置、`/VE` 表达式或手动切换。隐藏任务仍可检查，隐藏的图片不解码。
- `state.marked` 记录最近的 MCID，可来自 `BDC` 内联字典或当前 `/Properties`。`form = None` 表示整页 `/Contents`；`Some(引用)` 表示该 Form 内部，不从页继承同号 MCID。结构目标 `structure` 只关联由 [结构树](../src/pdf/text/structure.rs)和 `/ParentTree` 回指确认的元素；Form 使用 `/MCR /Stm` 和自己的 `/StructParents`。无目标时保留 MCID，不猜测替换文字。`/StmOwn`、`/OBJR` 不支持。

## 图像、扫描页与批注

`prepared.tasks()` 保持页面调用顺序，最后是批注外观。检查 `Operation::Image { reference, .. }` 时，`prepared.image(reference)` 给出[图像](../src/pdf/graphics/image.rs)的宽高、色彩空间和从上到下紧排列的 `samples`，同一对象只解码一次。支持 8 位 DeviceGray 和 DeviceRGB，复用已有流解码器（含 Flate）。图像映到用户空间单位正方形，再用当前 CTM 和视口变换，在全局像素中心按最近邻取样。无需字形层的扫描页可直接绘制到 `Format::Gray8`；给离线 OCR 传瓦片时带上 `stride`，定位结果用 `view.to_user` 还原。此处不执行识别。不支持图片蒙版、显式 `/Decode`、DCT、复杂透明和印刷色彩。

页面没有 `/Contents` 也要准备批注。支持 `/Highlight` 的单个间接 `/AP /N` Form，不用 `/Rect` 自造颜色。外观按 Matrix 变换 BBox 的四角，把外接框适配到 Rect，再按原 BBox 裁剪；不继承正文末尾的裁剪。`prepared.highlights()` 只列出可见高亮，`prepared.hit_test(user)` 从最上层回查 Rect 和 ISO 顺序的凸四边形（没有 QuadPoints 时只查 Rect），返回原始[批注](../src/pdf/text/fields.rs)，`contents.text` 是展示文字。原始几何顺序不变，不选择外观状态、不改写 PDF。

## 预算与错误

正文和外观两次解释分别最多 `min(Limits.entries, 65536)` 个运算符，合计最多 65,536 个任务。每个作用域最多 64 层 `q` 和 64 层标记，最多嵌套 16 层 Form；单路径最多 16,384 条命令，虚线最多 256 项。正文和重复调用的 Form 最终解码内容累计受 `Limits.decoded_bytes` 限制；准备阶段的外观内容和不同可见图片的像素共享另一份相同上限。图片编码长度总和与资源字典读取分别按 `Limits.section_bytes` 计费。每次绘制瓦片累计最多申请 16 MiB 裁剪蒙版，每次求交占 `宽 × 高` 字节；超限时可缩小瓦片。

资源缺失或栈不平衡返回 `Invalid`，图片尺寸溢出或样本长度不符返回 `Bounds`，递归引用返回 `Cycle`，超限返回 `Limit`，不支持的指令（如内联图片 `BI`、扩展图形状态 `gs`）返回 `Unsupported`，不交付部分列表。绘制错误或取消时瓦片可能已写入部分像素，必须丢弃，不能发布。

## 复现像素检查

在仓库根目录运行[图形测试](../tests/pdf_graphics.rs)和[外观测试](../tests/pdf_appearances.rs)。第一条只用自造 PDF；第二条需按 [M1 样例说明](m1-fixtures.md) 放置 PDF Association 原件。

```sh
cargo test --locked --test pdf_graphics --test pdf_appearances
HEBI_PDF_EXAMPLES="$PWD/knowledge/data_room/raw/pdf/pdf20examples" cargo test --locked --test pdf_graphics --test pdf_appearances -- --include-ignored
```

- `Simple PDF 2.0 file.pdf`：页 4 的流 5 依次画黑色直线、`[4 6]` 虚线、浅蓝底红边矩形和灰色曲线，流 6 保留 `Hello World`。在 1224 × 792 白底 RGBA8 图上，矩形内部为 `(128,191,255)`，外框含边界的像素范围为 `x=399..500`、`y=41..192`，曲线含描边范围为 `x=599..800`、`y=41..192`（均含两端）。测试还逐像素核对直线和虚线的宽度、相位及空隙。
- `pdf20-utf8-test.pdf`：页对象 12 的流 15 在五次 `TJ` 后依次调用图像 19、Form 17、Form 18。图像是 468 × 234 的 RGB8，解码后 328,536 字节，CRC32 为 `3575319a`；页 MCID 4 指向结构元素 24。原件 `/OFF [3 0 R 4 0 R]`，两矩形默认都不可见。仅在内存副本中把默认配置改为开，确认蓝色在红色前面，且蓝色右边截在 `x=560`（不含）。
- `PDF 2.0 UTF-8 string and annotation.pdf`：页对象 5 无内容流，批注 2 的外观 3 绘出黄色矩形。默认用户坐标 `(250,218)` 命中「ไฮไลต์ข้อความ」，`(99,218)` 未命中。
- 自造 PDF 覆盖跨流衔接、同名资源遮蔽、非矩形裁剪、异常输入和深栈。四个旋转方向都核对非零 CropBox、瓦片与整图对应像素，并把设备坐标舍入为整数后反查，要求误差不超过 1 设备像素。
