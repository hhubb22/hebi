# M0 CPU 参考绘制与 PDF 依赖

## 像素约定

`raster::Surface` 接管一个 `Box<[u8]>`。先用 `Layout::byte_len` 计算字节数并预留预算，再分配内存。宽高必须非零，stride 以字节计，至少能容纳一行有效像素。缓冲长度必须恰好等于 stride × 高度，包括末行填充。接口检查乘法溢出和 Rust 切片长度上限。

左上角为原点，向右、向下为正。像素按行存放。RGBA8 按红、绿、蓝、透明度排列，使用非预乘 alpha，在编码后的 sRGB 通道值上执行 source-over。Gray8 为不透明灰度，先按整数公式 `(77R + 150G + 29B + 128) >> 8` 转换源色，再按透明度混合。填充字节保持不变。通过 `bytes()` 借用只读像素，或用 `into_bytes()` 消耗表面并取回原分配。宿主在最后一个使用者归还前保留相应的缓冲租借。

`fill` 将一组顶点隐式闭合，按仿射矩阵映射到设备坐标，再舍入到 1/256 像素。扫描线在像素中心按奇偶规则采样，左上边界包含，右下边界排除。矩形裁剪使用设备坐标半开区间。非有限坐标、变换后绝对值超过 `u32::MAX` 的坐标和少于三个顶点的路径会在写入前返回错误。临时空间随顶点数线性增长，调用方还需限制输入路径复杂度。

## 纯 Rust PDF 路径

下表取自当前锁文件、`cargo tree` 和本地 crate 清单的 license 字段。PDF 引导、交叉引用、对象流和参考绘制由仓库源码实现，绘制本身仅用标准库。表中列出 PDF Flate 解码实际启用的外部依赖。

| 包 | 版本 | 用途 | 声明的许可证 |
|---|---|---|---|
| miniz_oxide | 0.9.1 | 有界 zlib 解压 | MIT OR Zlib OR Apache-2.0 |
| adler2 | 2.0.1 | Adler-32 校验 | 0BSD OR MIT OR Apache-2.0 |
| simd-adler32 | 0.3.10 | Adler-32 校验 | MIT |

在 Windows 宿主运行参考像素测试，另对 `wasm32-unknown-unknown` 交叉编译库。以下命令可复核依赖、测试与构建。浏览器执行和宿主缓冲交接仍需平台验证。

```sh
cargo metadata --format-version 1 --locked
cargo tree --locked --target wasm32-unknown-unknown -p miniz_oxide
cargo test --locked --test raster
cargo build --locked --lib --target wasm32-unknown-unknown
```

## 范围

本阶段直接用多边形验证像素。完整 PDF 页面仍需内容流解释、曲线和描边、抗锯齿、字体、图片、透明组和色彩管理。只实现矩形裁剪及单轮廓填充。灰度公式未做面板校准。参考向量见 [像素测试](../tests/raster.rs)，覆盖精确 RGBA、Gray8、凹多边形、裁剪、透明度、行填充及缓冲归还。
