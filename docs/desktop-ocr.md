# Desktop：离线识别获准的英文裁片

[独立 Rust 包](../hosts/desktop/ocr/Cargo.toml)实现核心的 [`OfflineOcr`](../src/access/ocr.rs)。实测环境为 **WSL2、Ubuntu 24.04、x86-64**，Rust 1.100.1，bubblewrap 0.9.0。这里只验证宿主从 Gray8 到词框的路径。没有接入 Windows WebView2、整页 PDF 渲染器、自动缺字检测或索引存储，也不要求核心或 WASM 链接 OCR 库。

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

[四项测试](../hosts/desktop/ocr/tests/offline.rs)必须全部通过；缺运行时不会跳过。只对公开夹具打印识别内容。正常路径检查 12 个词的大小写、标点、行序和页内中心位置（每轴容差 8 像素），以及修订、模型和裁片摘要。例：`PRESIDENT` 框 `(108,79,290,38)`、置信度 `95.93`；`Washington,` 框 `(59,80,194,31)`、置信度 `96.31`。`EXECUTIVE` 实测只有 `48.10`，不能据此推断通用准确率。其他测试验证拒绝 OCR、越过授权区域、索引拒绝、晚到撤权、超预算、运行时缺失、前台抢占和恢复。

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
