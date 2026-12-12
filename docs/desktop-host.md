# Windows 桌面宿主示例

桌面示例用两个 WebView2 窗口加载同一份固定章节。程序会替换章节副本并关闭其中一个视图，检查快照、锚点、[像素缓冲](cpu-raster.md#像素约定)和另一个窗口是否仍然有效。

## 运行示例

在 Windows x64 上，从仓库根目录用 PowerShell 7 运行以下命令。需要 [Rust 工具链和 MSVC 链接器](../CONTRIBUTING.md#本地开发)、.NET Framework 4.8 和 WebView2 运行时。脚本按默认 Cargo 输出路径读取 `target/debug/examples/desktop_probe.dll`。

```powershell
./hosts/desktop/run.ps1
```

[运行脚本](../hosts/desktop/run.ps1)首次从 NuGet 下载 WebView2 SDK 1.0.4370.26，核对固定 SHA-256，调用系统 C# 编译器构建 WinForms 原型。宿主程序、SDK、浏览器配置和章节副本位于 `target/desktop`。两个窗口不可见，测试只改写该目录内的章节副本，结束时自动退出。

成功时先输出两行带有 `view=` 和 `anchor=` 的记录，最后一行以 `PASS: two windows` 开头，以 `zero live handles` 结束。若提示 `WebView2 package checksum mismatch`，先核对下载来源和版本。将损坏的 `target/desktop/webview2.zip` 移出缓存目录后重跑，脚本会重新下载并校验。

## 资源接口与缓冲所有权

- [Rust 适配器](../hosts/desktop/bridge.rs) 是单独的原生示例。C ABI 版本为 1，资源编号 1 表示固定 UTF-8 章节，2 表示左上原点、逐行向下、非预乘 sRGB RGBA8 的 2 × 2 图块。未知版本、关闭的视图和未知资源均返回空句柄。导出函数在边界捕获可展开的 panic。
- 所有调用限定在同一 UI 线程。每个视图固定独立的只读文件快照，打开后替换源文件，两次加载都应得到原文。每个缓冲有独立租借编号，宿主只能在释放前读取指定长度，复制后显式归还。关闭视图不会释放在途图块。迟到结果不得显示，重复释放必须失败。
- [宿主](../hosts/desktop/Probe.cs) 通过 WebResourceRequested 仅提供本视图固定地址的 GET 文档。每个视图采用不同来源、InPrivate 模式、导航限制和 CSP。禁用内容脚本、宿主对象和消息。注入的宿主脚本确认示例脚本没有运行。
- Rust 按样例源文本计算 UTF-16 偏移，目标之前含非 BMP 字符。宿主在固定段落的首个文本节点上建立 Range，核对文字，并在改变段落宽度后重测矩形。该映射只适用于此受控章节，尚未覆盖一般 XHTML 源节点映射、真实授权和所有网络请求类型。

## 如何解读输出

两个窗口的锚点宽度和高度都应为正，窄布局的纵坐标应增大。首个视图销毁后，旧句柄不能再读资源或定位，另一窗口仍能访问 DOM。程序逐字节核对 16 字节图块，最后活动句柄与缓冲总数应为 0。该示例只覆盖 Windows 桌面宿主。
