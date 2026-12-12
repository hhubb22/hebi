# CPU 参考绘制与像素缓冲

用 [`raster::Surface`](../src/raster.rs) 在已有缓冲上填充或描画路径。[Web](web-host.md)、[Windows](desktop-host.md) 和 [iOS](ios-host.md) 示例使用 RGBA8 传递像素，[墨水屏](eink.md)使用 Gray8 量化和刷新。要从 PDF 内容流绘制路径，请用 [PDF 绘制器](pdf-graphics.md)。

## 创建表面

例如，一张 3 × 2 的 RGBA8 表面每行有 12 个有效字节。如果行跨度取 16，缓冲就需要 32 字节。仅分配 24 字节会得到 `Length` 错误。行跨度小于 12 则会得到 `Stride` 错误。

## 像素约定

`raster::Surface` 接管一个 `Box<[u8]>`。先用 `Layout::byte_len` 计算字节数并预留预算，再分配内存。宽高必须非零，stride 以字节计，至少能容纳一行有效像素。缓冲长度必须恰好等于 stride × 高度，包括末行填充。接口检查乘法溢出和 Rust 切片长度上限。

左上角为原点，向右、向下为正。像素按行存放。RGBA8 按红、绿、蓝、透明度排列，使用非预乘 alpha，在编码后的 sRGB 通道值上执行 source-over。Gray8 为不透明灰度，先按整数公式 `(77R + 150G + 29B + 128) >> 8` 转换源色，再按透明度混合。填充字节保持不变。通过 `bytes()` 借用只读像素，或用 `into_bytes()` 消耗表面并取回原分配。宿主在最后一个使用者归还前保留相应的缓冲租借。

`Surface::fill` 仍接受至少三个顶点，隐式闭合并按奇偶规则填充。它和 `draw_path` 共用扫描线：按仿射矩阵映射到设备坐标，再舍入到 1/256 像素，在像素中心采样，包含左、上边界，排除右、下边界。矩形裁剪使用设备坐标半开区间 `[x0..x1, y0..y1]`。

## 绘制路径与瓦片

原生 EPUB 和 PDF 都可向 [Surface::draw_path](../src/raster.rs) 传入一组 [PathCommand](../src/raster/path.rs)、画法 `Paint`、用户到设备的 `Affine`、裁剪范围、RGBA 源色和 `&source::Cancellation`。

- 以 `MoveTo` 开始子路径，接 `LineTo`、`QuadTo`（一个控制点和终点）或 `CubicTo`（两个控制点和终点）。`Close` 连回起点。曲线自适应二分，以设备坐标每轴 1/32 像素为中心线细分容差，虚线距离按折线近似。
- `Paint::Fill` 会隐式闭合每个子路径。带孔字形的全部轮廓要在同一次调用中传入：`FillRule::EvenOdd` 按奇偶数判断，`FillRule::NonZero` 需要内外轮廓方向相反才能留孔。
- `Paint::Stroke { width, dash, phase }` 只在显式闭合时连接首尾。线宽必须为正，端点平截，尖角连接的斜接比超过 10 时改用斜切。先在用户空间量取线宽、虚线和相位，再变换描边轮廓；非均匀缩放时横线与竖线的设备宽度可以不同。一次描边的重叠处只混合一次。
- `Paint::Hairline { dash, phase }` 对应 PDF 的零宽线，在设备空间绘制一像素宽的描边。虚线和相位仍按用户空间量取。
- `dash` 为空是实线，否则从实段开始交替画线、留空，长度非负且不能全为零，奇数项数组重复两次构成周期。`phase` 表示从周期起点跳过的距离，按周期取模。每个子路径重置相位，分段、曲线细分和瓦片边界不重置。

整图默认原点为 `[0, 0]`。分瓦片时，用 `Surface::new(layout, bytes)?.with_origin([x, y])` 指定瓦片左上角在整图中的整数位置。每块传入**相同的完整路径、矩阵、相位和全局裁剪**。不要预先截断路径，也不要再平移矩阵。写入范围为裁剪矩形与瓦片的交集。

## 工作区与失败处理

单次调用最多接受 16,384 条命令（`fill` 为顶点数）、256 项虚线，曲线最多二分 16 层。直线段（含细分结果）和虚线换段合计最多 65,536 次，最多保留 65,536 条非水平边。工作区按需申请，边表最多 2 MiB，扫描行交点最多 512 KiB；考虑边表扩容时新旧分配共存，可为每个并行调用预留 3 MiB，另计输入、像素、栈和分配器开销。

非有限参数、变换后绝对值超过 `u32::MAX` 的坐标或非法路径返回 `InvalidPath`。超限返回 `LimitExceeded`，申请失败返回 `Allocation`，均在写像素前失败。`draw_path` 在路径展开和扫描期间检查取消信号。收到 `Cancelled` 时瓦片可能已部分写入，应丢弃，不能发布。所有返回路径都释放临时工作区；表面仍持有原像素缓冲，宿主仍需按租借协议归还。

## 纯 Rust PDF 路径

[PDF 引导与交叉引用](../src/pdf.rs)、[对象流](../src/pdf/stream.rs)和参考绘制由仓库源码实现，绘制本身仅用标准库。下表列出 [Cargo.lock](../Cargo.lock) 中 PDF Flate 解码用到的外部依赖。

| 包 | 版本 | 用途 | 声明的许可证 |
|---|---|---|---|
| flate2 | 1.1.11 | 分块 zlib 解压与流结束检查 | MIT OR Apache-2.0 |
| crc32fast | 1.5.6 | flate2 引入的 CRC 校验库 | MIT OR Apache-2.0 |
| cfg-if | 1.0.5 | crc32fast 的条件编译 | MIT OR Apache-2.0 |
| miniz_oxide | 0.9.1 | flate2 的 Rust 解压后端 | MIT OR Zlib OR Apache-2.0 |
| adler2 | 2.0.1 | Adler-32 校验 | 0BSD OR MIT OR Apache-2.0 |
| simd-adler32 | 0.3.10 | Adler-32 校验 | MIT |

在仓库根目录执行以下命令，复核依赖、原生像素测试和 `wasm32-unknown-unknown` 交叉编译。构建成功不代表已在浏览器中执行或验证过宿主缓冲交接。

```sh
cargo metadata --format-version 1 --locked
cargo tree --locked --target wasm32-unknown-unknown -p flate2
cargo test --locked --test raster --test raster_paths
cargo build --locked --lib --target wasm32-unknown-unknown
```

## 范围

本层接收几何轮廓，不解析字体或页面指令。`draw_path` 接受矩形裁剪，[PDF 绘制器](pdf-graphics.md)还可叠加瓦片内的非矩形蒙版。使用单点采样，不实现抗锯齿、透明组或色彩管理。灰度公式未做面板校准。[像素测试](../tests/raster.rs) 检查精确颜色、透明度、裁剪及缓冲归还；[路径测试](../tests/raster_paths.rs) 对照带孔轮廓、边界、开闭描边、相位和非均匀缩放，将同一场景分别绘成 Gray8、RGBA8，对比六块带行填充的瓦片与整图的有效像素，并检查裁剪外和行填充未变。
