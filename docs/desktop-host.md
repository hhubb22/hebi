# Windows 桌面宿主示例

同一份本地文档可以在两扇 WinForms 窗口中独立翻页、调整布局和保存高亮。EPUB 由 WebView2 排版静态 XHTML；PDF 由 Rust 核心绘制 [CPU 瓦片](cpu-raster.md#像素约定)，不调用系统 PDF 查看器。示例仅用于公开、未加密的样本，输入上限为 32 MiB、4096 个章节或页面。

## 打开一本书

在有交互桌面的 Windows x64 上，从仓库根目录运行 Windows PowerShell。需要 [Rust 1.100.1 和 MSVC 链接器](../CONTRIBUTING.md#本地开发)、.NET Framework 4.8 和 WebView2 运行时。将路径换成本地文件：

```powershell
.\hosts\desktop\run.ps1 -Book '..\hebi-epub-fixtures\pkg-spine-progression_rtl.epub'
.\hosts\desktop\run.ps1 -Book '.\knowledge\data_room\raw\pdf\pdf20examples\PDF 2.0 with offset start.pdf'
```

用下拉框跳到章节或 PDF 页，`Next` / `Prev` 按逻辑顺序翻页；RTL 书的前进按钮在左侧。`+` / `-` 调整字号或 PDF 比例，`Rotate` 将 PDF 顺时针旋转 90°。拖选正文或 PDF 字形后点 `Highlight`。关闭两扇窗口后脚本退出，重跑同一条命令检查进度与高亮。

每个窗口各有一份只读快照和[阅读会话](navigation.md)。进度在显示确认后才写入，保存的是章节起点的 CFI 或 PDF 页对象，不是滚动位置、字号或旋转角度。同一路径、同一 SHA-256 修订共享 `target/desktop/sidecars` 中的[本地记录](sidecar.md)。最近打开的窗口接管进度；旧窗口出现 `other writer` 时仍可阅读和保存高亮，但不能覆盖新窗口的进度。切页或重排时重新读取已提交的高亮。记录是明文，可能含选区和上下文，不要提交。

## 运行自动检查

按[样例来源说明](m1-fixtures.md#离线导入及预期来源)准备下列文件。目录可由 `-EpubRoot`、`-PdfRoot` 指定，或设置 `HEBI_EPUB_EXAMPLES`、`HEBI_PDF_EXAMPLES`。两者均未设置时默认使用命令中的目录。

| 目录 | 文件 |
| --- | --- |
| EPUB | `pkg-spine-progression_rtl.epub`、`lay-fxl-page-spread-right.epub` |
| PDF | `PDF 2.0 with offset start.pdf`、`PDF 2.0 with page level output intent.pdf` |

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\hosts\desktop\run.ps1 `
    -EpubRoot '..\hebi-epub-fixtures' -PdfRoot '.\knowledge\data_room\raw\pdf\pdf20examples'
```

[脚本](../hosts/desktop/run.ps1)首次从 NuGet 下载 WebView2 SDK 1.0.4370.26，核对 SHA-256，用 `cargo build --locked --example desktop_probe` 构建 DLL，再用系统 C# 编译器构建宿主。保留默认 Cargo 输出目录。离线时可预放同版本包到 `target/desktop/webview2.zip`；校验失败时先检查来源与版本，不要跳过校验。

[自动检查](../hosts/desktop/Probe.cs)会显示窗口并自动操作，请等待退出。`evidence=` 给出本次独立的 `target/desktop/check-…` 目录，内含截图和 `sidecars`。程序只替换该目录中的书籍副本，结束时复核四份输入的摘要。成功时退出码为 0，末行是 `PASS: two windows, zero live handles and buffers`。

- **RTL**：确认 1→2→3→4，再选目录第 3 项。用 DOM 选区保存 `third`，字号从 100% 到 125% 后重测插入点和高亮宽度。另一窗口留在第 2 章，不能画出第 3 章的标记。在下一章尚未确认时关窗，重开应仍在第 3 章。
- **PDF**：核对 `656 + 4248 = 4904` 的物理交叉引用偏移。检查实际位图上字形附近有墨迹，并在缩放、旋转和重开后反查 `PDF 2.0` 的字形区间 `[10,17)`。offset 原件仅一页，前后按钮均禁用；翻页和按页跳转另用双页原件检查。
- **资源与生命周期**：同一路径改放另一份书，新窗口不能继承旧修订的高亮，已打开的窗口仍读原快照。固定版式原件检查 CSS 与字体加载。因原样本不含位图，另在独立对照副本中加入刚截取的 PNG 与脚本，检查图片解码、脚本未执行。还检查错属租借、过期帧、截短缓冲、错误步幅、关窗后延迟归还和重复释放。

Windows x64 实测环境：Windows PowerShell 5.1.26100.10248，Rust 1.100.1 MSVC，WebView2 **运行时** 158.0.4370.61。复验时以控制台 `WebView2 … view=…` 为准，SDK 版本不是运行时版本。以上为双窗口专项检查。要覆盖九份主样例、40 个独立锚点和三页保存竞态，使用[完整矩阵入口](m1-fixtures.md#native)的 `-Matrix` 参数并安装 Python 3.10+。结果见 [M1 记录](m1-acceptance.md)。macOS 和 Linux 桌面界面仍未验证。

## 资源接口与缓冲所有权

1. [C ABI v2](../hosts/desktop/bridge.rs) 限同一 UI 线程调用。`hebi_call(version, view, frame, data, length)` 读取调用者在调用期间保持有效的 UTF-8 JSON，最多 1 MiB。`open` 传零视图和零帧，后续调用携带返回的视图和当前帧。未知版本、非法命令、失效句柄或可展开的 panic 不跨 ABI 传播；失败时没有租借。
2. [Rust 执行器](../hosts/desktop/reading.rs)固定文件快照、验证修订，每次导航或重排更换帧。WebView2 仅通过 `WebResourceRequested` 响应本视图、本帧的 GET 和相符的资源类型。每个视图有独立来源，启用 InPrivate 与 CSP，禁用出版物脚本、宿主对象和消息。宿主使用 [CfiMap](../examples/web/cfi-map.js) 在源节点的 UTF-16 偏移与 DOM Range 间转换。
3. [绑定](../hosts/desktop/Native.cs)先检查归属、指针与长度。PDF 瓦片为左上原点、逐行向下的非预乘 RGBA8，每块最多 128 行；要求 `stride = 4 × width` 且长度等于 `stride × height`。[窗口](../hosts/desktop/Window.cs)交换红蓝通道，复制到位图，等待绘制后确认；命中用同一帧的逆变换。
4. 每份成功响应都须调用 `hebi_release(view, lease)`。`hebi_close(view)` 关闭会话并等执行器退出，不撤销已交付的缓冲。迟到结果只能归还，不能再显示。`hebi_outstanding()` 统计本线程仍持有的视图和租借。
