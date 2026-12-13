# Desktop：离线识别、查找和高亮 PDF 扫描词

[独立 Rust 包](../hosts/desktop/ocr/Cargo.toml)用 Hebi 的[字形层](pdf-glyphs.md)和[页面合成器](pdf-graphics.md)生成单页内存索引和 Gray8 栅格。只有获准且没有可靠原生文字的图像区域才送入本地英文 OCR。读者可通过同一接口查找、点击和高亮两种来源的文字。实测环境为 **WSL2、Ubuntu 24.04、x86-64**，Rust 1.100.1，bubblewrap 0.9.0。覆盖宿主库和 CPU 瓦片，不含 Windows WebView2、浏览器、持久化索引或写回 PDF；核心和 WASM 不链接 OCR 库。

## 从仓库根目录复验

需要 `curl`、`sha256sum`、`dpkg-deb`，以及 `/usr/bin/` 下的 `nice`、`prlimit`、`bwrap`。内核须允许非特权用户创建用户、网络、PID 和 IPC 命名空间。先在联网时准备固定运行时和 Rust 依赖，**不需要 sudo**：

```sh
export PATH="$(dirname "$(rustup which --toolchain 1.100.1 cargo)"):$PATH"
manifest=hosts/desktop/ocr/Cargo.toml
export HEBI_OCR_ROOT="$(mktemp -d)/runtime"
sh hosts/desktop/ocr/install.sh "$HEBI_OCR_ROOT"
cargo fetch --locked --manifest-path "$manifest"
LD_LIBRARY_PATH="$HEBI_OCR_ROOT/usr/lib/x86_64-linux-gnu" "$HEBI_OCR_ROOT/usr/bin/tesseract" --version
```

[安装脚本](../hosts/desktop/ocr/install.sh)只在指定的新目录下载、校验并解包 7 个 Ubuntu Noble 包，不运行包安装钩子。应看到 7 个 `OK`、`tesseract 5.3.4` 和 `leptonica-1.82.0`。若提示缺库，用上面的 `LD_LIBRARY_PATH` 配合 `ldd` 检查原有系统库，尤其是 `libcurl4t64`、`libgomp1`、`libpng16-16t64`、`libjpeg8`、`libtiff6`、`libwebp7`、`libwebpmux3` 及其依赖。重装请换空的新路径重跑脚本。保留校验过的包可避免镜像下架旧版本；离线重装时对照脚本复核 SHA-256，再逐个 `dpkg-deb -x` 到同一个新目录。不要替换成机器上其他版本。

在同一个终端中隔离网络运行，或复用上次的绝对路径设置 `HEBI_OCR_ROOT`。`--offline` 限制 Cargo，`unshare -rn` 另把整个测试进程放入无外网的网络命名空间：

```sh
unshare -rn cargo test --offline --locked --manifest-path "$manifest" -- --nocapture
```

[执行器测试](../hosts/desktop/ocr/tests/offline.rs) 4 项和 [PDF 测试](../hosts/desktop/ocr/tests/offline/pdf.rs) 8 项应全部通过，缺运行时不会跳过。只对公开夹具打印识别内容。要单独测每页耗时和内存峰值，用 GNU `time` 包装测试程序而不是 Cargo：

```sh
for name in scan mixed; do
  CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER='/usr/bin/time -f elapsed=%e,maxrss_kib=%M' \
    unshare -rn cargo test --offline --locked --manifest-path "$manifest" \
    --test offline -- --exact "pdf::$name" --nocapture || exit 1
done
unshare -rn cargo test --offline --locked --manifest-path "$manifest" --test offline pdf::projection -- --nocapture
```

## 两页 PDF 实测

测试直接读取 [controls.pdf](../tests/fixtures/ocr/controls.pdf)，SHA-256 为 `4acd40ab10ff3f48a846b2a7e8f21eecfdb75eb54908bf153dec1f760426ba0b`。只在识别完成后读取 `.gray` 文件作为独立像素对照。完整预标词、页尺寸和授权矩形见文末。

| 页对象 | 实际 OCR 输出（保留大小写与标点） | 逐词查找、点击、高亮 | 最大框边偏差 / 中心偏差 |
| --- | --- | --- | --- |
| `3 0 R` | `PRESIDENT OF THE UNITED STATES.`、第二行 `EXECUTIVE ORDER` | 7/7 | 1 px / 3 px |
| `4 0 R` | `Washington, Saturday, March 14, 1936` | 5/5 | 1 px / 1.5 px |

混合页另有一个 **原生** `Native heading`。索引前后查找都只出现一次，完整 `Locator` 相同：页 `4 0 R`、流 `6 0 R`、字形 `0..14` 和原来的 14 个四边形。测试在每个预标词中心反查同一定位，检查高亮后相应像素变色、空白点不命中。OCR 词不伪造流或字形编号。

- **识别框偏差**：在 PDFium 对照图的人工分词窗口内，取灰度 `<128` 的墨迹外接框，比较四条半开边界的最大绝对差（测试上限 2 px）。中心与预标中心按轴取最大绝对差（上限 8 px）。如 `PRESIDENT` 的 `(左,上,右,下)` 为 `(108,79,398,117)`，对照 `(109,79,397,116)`，置信度 95.93；`Washington,` 为 `(59,80,253,111)`，与对照一致，置信度 96.31。`EXECUTIVE` 只有 48.10，样本不能代表通用精度。
- **坐标往返误差**：在内存中给扫描页追加四种 PDF 修订，`CropBox` 左下角 `(7,11)`、`UserUnit=2`、旋转 0°/90°/180°/270°，对应调整图像矩阵，保持扫描内容正立。以 96 逻辑 DPI、DPR 1.5 重画并分别执行识别，裁片偏移 `(48,36)`。以 `(x,y)` 表示整页识别像素，令 `u=x/4, v=y/4`，独立预期页坐标依次为 `(7+u,75-v)`、`(7+v,11+u)`、`(295-u,11+v)`、`(71-v,299-u)`。7 词 × 4 角 × 4 方向均精确相符。再以显示比例 1.3、DPR 1.25、瓦片原点 `(17,12)` 显示，舍入到整设备像素后反查，与独立坐标比较欧氏距离，四向最大均为 **0.534000 设备像素**（上限 1）。此项不计模型框偏差，也不验证倒置文字识别。

单次 `test` 配置、按上面命令逐页独立运行。`render` 从内存 PDF 求摘要、打开页树、排字、解图到整页 Gray8；`ocr` 从裁切、运行时校验、启动进程到解析及索引提交。`%M` 为 Linux 对测试程序及已回收子进程报告的最大单进程 RSS，不是各进程内存之和，也不是预算上限。耗时随负载变化。

| 页 | 整页 / 裁片字节 | render / ocr | 测试墙钟 | 峰值 RSS |
| --- | ---: | ---: | ---: | ---: |
| 扫描 | 294912 / 194304 | 23.77 / 222.64 ms | 0.25 s | 35860 KiB |
| 混合 | 105984 / 40800 | 7.70 / 194.62 ms | 0.20 s | 34896 KiB |

| 页 | Rust 整页 Gray8 SHA-256 | 交给引擎的裁片 SHA-256（不含 PGM 头） |
| --- | --- | --- |
| 扫描 | `5b1061a2e99499d71c766a7273fce56dbeb7d4bef024967f17abb39a2a97829d` | `0c72e01c3136904461732c9718c70a7471a2058380037cc95c94db7a7fdbcc68` |
| 混合 | `f7a69723d75849a06a0e64c1d962ab3d34b2b18f488f3be29d51c3f02fc8fda1` | `25af48e920eedef48c4c907433a7c4042bcd7bebc48950874324fb59a9dab1f3` |

两页裁片都与独立对照的裁片摘要一致。混合页整图含原生标题，整图摘要与 PDFium 版本不同，不把整图相等当作识别条件。

## 引擎、许可与输入边界

| 组件 | 版本与许可 | 解包文件 SHA-256 |
| --- | --- | --- |
| [Tesseract](https://github.com/tesseract-ocr/tesseract/tree/5.3.4) CLI | `5.3.4-1build5`，Apache-2.0 | `9f831cab7525c3dab04af41bda35182af7ea1df9dceeaaa2f3bf207ac45c06a5` |
| `libtesseract.so.5` | 同上 | `0d3b71cd757860c6639918c1b2d9407c8652ee22babc8d5c5f18cc35dde6334b` |
| [tessdata_fast](https://github.com/tesseract-ocr/tessdata_fast) `eng.traineddata` | `tesseract-ocr-eng` 包 `1:4.1.0-2`，模型标识 `4.00.00alpha:eng:synth20170629`，仅英语，Apache-2.0 | `7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2` |
| Leptonica `liblept.so.5` | `1.82.0-3build4`，BSD-2-Clause | `b31a50179665871ddb6bdbcfeefc8673febaa29a006e78136024d4083b6ee5e5` |

包内许可见 `$HEBI_OCR_ROOT/usr/share/doc/<包名>/copyright`。本仓库不分发引擎、动态库或模型。把运行时放在宿主管理的可信本地目录，识别期间不可替换其中的文件。每次启动前，[后台线程](../hosts/desktop/ocr/src/engine.rs)复核以上文件和其余三个解包库的摘要；系统动态加载器、系统库和隔离工具仍由宿主提供。

只把获准的紧排字节加上 `P5` 头送入匿名管道。引擎固定为 `stdin stdout -l eng --oem 1 --psm 6`（单个文本块），显式传入 DPI，输出 TSV，丢弃标准错误。不传文件名、不写临时图、不继承代理或模型搜索路径。`bwrap` 隔离网络、PID 和 IPC，只读挂载库与固定文件，根目录只读，子进程文件大小和 core 限额为零。没有隔离时不降级运行。这里约束的是应用与子进程的读写，不代替操作系统的交换区、休眠或崩溃转储策略。

## 接入宿主

### PDF 单页索引

1. 用同一固定源的 `Bootstrap` 和 `Page` 调用 [`PdfIndex::render`](../hosts/desktop/ocr/src/pdf.rs)。`Access` 带当前租约、会话及单调时钟读数；此入口要求 `Ready`、`Read` 和 `Index`。`PageSpec` 指定可信文档身份与修订、不可复用的栅格句柄、逻辑 DPI、DPR 和整页像素预算。实际 DPI 为逻辑 DPI × DPR，传引擎时四舍五入；几何计算不取整。调用返回索引和独立的受保护整页像素，最后一次派发后即可丢弃整页像素。
2. 把 `index.raster().clone()` 设为当前执行器栅格。用 `index.recognize(&mut executor, access, &pixels, crop)` 提交宿主选定的精确授权矩形；`Region.page` 为页对象号。候选须位于可见轴对齐图片的投影范围内。若与可映射、非缺失、非空白的原生字格外接框或已收录的裁片相交，保守拒绝整块，不自动拆分；请换用独立获准的缺字区。最终由核心复核 `Ocr` 和区域。未做复杂遮挡推断、跨模型去重或整书排版分析。
3. 后台等待 future，在与撤权相同的串行队列上，用**最新** `Access` 调用 `index.commit(&executor, access, completion)`。仅当前页、队列和同一次请求可接收，复核文档修订、栅格和租约的实例、代次、权限及期限。翻页、换修订、撤权或关闭时丢弃旧索引、像素和选区；丢弃索引也会取消在途任务。`Completion` 仍占单槽，可直接丢弃，不要无限保留。
4. 每次查询都传入当前 `Access`。`index.lookup(access, Query::Search(text), callback)` 先查原生层，再按批次和引擎顺序查 OCR（区分大小写的单词内子串，不跨词）。点击用 `Query::At(display.to_user(local, tile.origin()))`。回调里的 `hit.source` 区分 `Native` 与 `Ocr { batch, word }`；用 `hit.highlight(&mut tile, &display, [255, 220, 0, 96])` 绘制临时选区，不要改动识别输入。查询许可不等于复制、导出或保存许可。

隔离测试在真实子进程收完像素后触发翻页、撤权、取消及换修订。即使放任旧任务成功返回，新页也查不到旧词；撤权后拒绝提交及查询；同页换摘要或关闭重开后旧结果均失效。已取回但未提交的结果也能取消。执行器通过弱引用观察 `crop_bytes()`，扫描和混合裁片分别为 194304 和 40800 字节，成功或取消返回后均为 0。测试还检查 `occupied()` 恢复为假并成功重提；这不代表操作系统立即归还 RSS。未授权的子矩形、误含标题的矩形，以及把真实原生字格移入已授权图像后的重叠区域均在派发前拒绝，不占槽。

### 已有 Gray8 栅格时的底层接口

1. 每个调度队列保留一个 [`DesktopOcr`](../hosts/desktop/ocr/src/lib.rs)。把可信的文档 `Identity`（含修订）、页与不可复用的栅格句柄、DPI、从页面到整幅像素的 `Affine` 绑定成 `Raster`。换栅格时更新 `executor.raster`；已派发的任务持有旧快照。整页 `GrayPage` 仍由 `AccessLease::decode` 保护。
2. 调用 `executor.recognize(&lease, &session, now, &page, region)`，不要直接调用 `submit`。先检查预算，再由核心校验授权层、页、栅格和精确区域并裁切；不接受相交或包含关系代替授权。后台等待返回的 future，不在翻页队列阻塞。索引提交时回到与撤权相同的串行队列，用**当前**时间调用 `lease.deliver(..., Destination::Index, ...)`；OCR 不授予索引权限，晚到结果也不能绕过检查。
3. `Recognition` 是整批词的 OCR 来源：引擎、语言、模型摘要、栅格元数据、授权矩形和不含 PGM 头的裁片 SHA-256。`words` 保留引擎顺序；`order` 是从 1 起算的块、段、行、词。`region` 为整幅栅格左上原点的半开矩形，已经加过裁片偏移；按页面变换的逆矩阵映射四角即可回页。`confidence` 是原始 0–100 值，不是校准概率。
4. 翻页前 `set_foreground(true)`，结束后 `set_foreground(false)` 再按新许可重提。撤权或关闭时调用 `cancel()`，丢弃 future 也会发出取消信号。后台检查取消、终止子进程并等待退出。任务已结束但 future 尚未取回的结果也会失效；已取回的结果仍须检查许可和目标栅格。没有自动排队或自动重试。引擎 `nice +10`，OpenMP 限一个线程。

取消与前台占用映射为 `Stale`；单槽占用、超过调用方像素额度或硬限（单边 32767、总计 4194304 像素、TSV 1 MiB、后台 15 秒）为 `OverBudget`。进程另限 512 MiB 虚拟地址空间。非法栅格、不可逆变换或 DPI 不在 70–2400 为 `InvalidRegion`。缺文件、摘要不符、隔离失败或引擎异常退出为 `MissingHostSupport`；无法安全解析的输出为 `Corrupt`。以上限额不含已有整页像素及下游索引，须由宿主另行预算。

## 复建公开夹具（可选）

[两页对照 PDF](../tests/fixtures/ocr/controls.pdf)使用美国政府 [1936 年 3 月 14 日《Federal Register》](https://www.govinfo.gov/content/pkg/FR-1936-03-14/pdf/FR-1936-03-14.pdf)首页的真实扫描图，依据 [1 CFR § 2.6](https://www.law.cornell.edu/cfr/text/1/2.6) 可不受限制地复制、再发布。新增的版面与标题为原创，按 CC0-1.0 提供。[生成器](../tests/fixtures/ocr/build.py)核对原件摘要，只取图像而非原件文字层，双三次放大两个不同片段，构造纯图页与含原生 `Native heading` 的混合页。用 PDFium 验证文字层后预渲染为无头紧排 Gray8。**只有生成公开测试资产时写这些文件**，执行器不调用生成器或 PDFium。

| 文件 / PDF 页对象 | 整图与 DPI | 授权 `(x,y,w,h)` | 预标词 |
| --- | --- | --- | --- |
| `scan.gray` / `3 0 R` | 1152×256，288 | `(48,36,1056,184)` | `PRESIDENT OF THE UNITED STATES.`，第二行 `EXECUTIVE ORDER` |
| `mixed.gray` / `4 0 R` | 736×144，144 | `(28,64,680,60)` | `Washington, Saturday, March 14, 1936`，不含原生标题 |

如需从来源逐字节复核，在联网准备阶段用 Python 3.12.3、zlib 1.3、`uv` 另建环境：

```sh
work=$(mktemp -d)
uv venv --python /usr/bin/python3 "$work/venv"
uv pip install --python "$work/venv/bin/python" pillow==13.0.0 pypdfium2==5.15.2
curl -fsSL https://www.govinfo.gov/content/pkg/FR-1936-03-14/pdf/FR-1936-03-14.pdf -o "$work/fr.pdf"
"$work/venv/bin/python" tests/fixtures/ocr/build.py "$work/fr.pdf" "$work/check"
cmp tests/fixtures/ocr/controls.pdf "$work/check/controls.pdf" &&
cmp tests/fixtures/ocr/scan.gray "$work/check/scan.gray" &&
cmp tests/fixtures/ocr/mixed.gray "$work/check/mixed.gray"
```
