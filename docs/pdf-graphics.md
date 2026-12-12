# 把 PDF 页面路径绘到 CPU 瓦片

先用同一份 `Bootstrap` 的 `page_tree` 取得 `Page`，再调用 `pdf.display_list(&page, &cancel)`。成功后可以用同一份绘制任务重画不同缩放和位置的瓦片，不必重新解析内容流。[解释器](../src/pdf/graphics.rs)保留文字和图片的调用位置，`render_paths` **只画路径**，包括 Form 内的路径。不要把这份输出当成含文字、图片和批注的完整页面。

## 坐标、绘制与反查

1. 调用 `pdf::graphics::Viewport::new(&page, scale, dpr)`。`scale` 表示每 1/72 英寸的逻辑像素数，`dpr` 是设备像素比。例如 `scale = 1.25`、`dpr = 1.5`、页面 `/UserUnit = 1.5` 时，每个默认用户单位对应 `2.8125` 设备像素。
2. `view.size()` 给出可见区域旋转后的浮点设备宽高。按需向上取整、分块，为 [Surface](cpu-raster.md) 预留并初始化像素；用 `with_origin([x, y])` 指定瓦片左上角在整图中的整数设备坐标。`list.render_paths(&mut surface, &view, &cancel)` 不清屏，也不改写行填充。所有瓦片使用同一 `view`，不要再次平移或旋转。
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
- `Do` 在当前资源字典解析 XObject。Form 调用在 `BeginForm` 和 `EndForm` 之间展开，叠加 Matrix、裁剪至 BBox，有独立状态栈。若有 Resources，则替换调用者字典；缺省时沿用调用者字典。图片只保留名称、引用和调用状态，不解码像素。`Text` 保留定位、字体、显示等原始操作数与运算符，字形位移留给文字处理层按顺序计算。`Marked` 保留标记内容，不判断可选图层可见性。

每页最多解释 `min(Limits.entries, 65536)` 个运算符、生成 65,536 个任务。每个作用域最多 64 层 `q` 和 64 层标记，最多嵌套 16 层 Form；单路径最多 16,384 条命令，虚线最多 256 项。页和重复调用的 Form 最终解码内容累计受 `Limits.decoded_bytes` 限制，资源字典读取另按 `Limits.section_bytes` 计费。每次绘制瓦片累计最多申请 16 MiB 裁剪蒙版，每次求交占 `宽 × 高` 字节；超限时可缩小瓦片。

截断、栈不平衡、递归引用、超限或不支持的指令（如内联图片 `BI`、扩展图形状态 `gs`）会返回错误，不交付部分列表。绘制错误或取消时瓦片可能已写入部分像素，必须丢弃，不能发布。

## 复现像素检查

在仓库根目录运行[图形测试](../tests/pdf_graphics.rs)。第一条只用自造 PDF；第二条需按 [M1 样例说明](m1-fixtures.md) 放置 PDF Association 原件，包含两个默认忽略的真实样例测试。

```sh
cargo test --locked --test pdf_graphics
HEBI_PDF_EXAMPLES="$PWD/knowledge/data_room/raw/pdf/pdf20examples" cargo test --locked --test pdf_graphics -- --include-ignored
```

- `Simple PDF 2.0 file.pdf`：页 4 的流 5 依次画黑色直线、`[4 6]` 虚线、浅蓝底红边矩形和灰色曲线，流 6 保留 `Hello World`。在 1224 × 792 白底 RGBA8 图上，矩形内部为 `(128,191,255)`，外框含边界的像素范围为 `x=399..500`、`y=41..192`，曲线含描边范围为 `x=599..800`、`y=41..192`（均含两端）。测试还逐像素核对直线和虚线的宽度、相位及空隙。
- `pdf20-utf8-test.pdf`：流 15 的五次 `TJ` 后依次调用图片 19、Form 17、Form 18；检查红蓝矩形及 BBox 外未着色区域。
- 自造 PDF 覆盖跨流衔接、同名资源遮蔽、非矩形裁剪、异常输入和深栈。四个旋转方向都核对非零 CropBox、瓦片与整图对应像素，并把设备坐标舍入为整数后反查，要求误差不超过 1 设备像素。
