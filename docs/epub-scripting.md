# 在临时 Chromium 上下文中复验 EPUB 脚本

**[Web 阅读器](web-host.md)仍只读静态章节。** [原 iframe 测试](web-host.md#出版物脚本隔离测试)中，移除帧后同一来源仍有存储，换端口不能证明已清除。本例用 Playwright 为每次打开创建独享的非持久浏览器上下文，撤权时销毁整个上下文。普通网页不能据此获得同等能力。

## 离线复现

从仓库根目录运行。需要[固定 Rust 工具链](../CONTRIBUTING.md#本地开发)、Python 3.10+、Node.js 24.22.2，以及[安装在 `target/web-test` 的 Playwright Core 1.64.1 和 Chromium Headless Shell](web-host.md#浏览器复验)。不需要 WASM 或外部书籍。打包命令只新建文件，复跑可直接使用原文件。

```sh
cargo build --locked --target-dir target --example script_epub
python -B tests/fixtures/m1/script.py target/atlas.epub
node examples/web/script-epub.mjs target/atlas.epub
node examples/web/script-epub.mjs target/atlas.epub --enable-sample
```

第一条 Node 命令应以 `STATIC ONLY: scripts disabled.` 结束。第二条显式允许本次测试用书请求执行脚本，只有两处实际点击均改变画面、隔离和回收检查均通过，才输出 `PASS: pinned atlas only; FXL spine and reflow container.`。可将 `HEBI_SCREENSHOTS` 设为已有目录，保留 `script-static.png`、`script-missing.png`、`script-fxl.png` 和 `script-container.png`。断言失败或等待超时返回非零；先核对浏览器版本、摘要及输出的请求和存储记录，不能将静态通过计为脚本通过。

## 允许执行的内容

[打包器](../tests/fixtures/m1/script.py)把原创样书《A pocket moon atlas》写成真实 EPUB。文字、图形和脚本采用 [CC0-1.0](https://creativecommons.org/publicdomain/zero/1.0/)，见 [OPF 声明](../tests/fixtures/m1/script/OPS/book.opf)。[Rust 示例](../examples/script_epub.rs)从文件取得最多 64 KiB 的不可变副本，**仅接受 SHA-256 `42f31cff997bfd844684973b920a535e664c85eabaf273beff7fbc7a1da3d9d5`**。若出现 `Not the pinned atlas`，从未修改的样书源重新打包到新文件。不能用其他 EPUB 或直接传 HTML。

每次打开用单独的 Rust 进程、`Session` 和测试许可。通过 `Container`、`Publication` 读取清单、阅读顺序与目录；逐章调用 `AccessLease::start_script`，仅交付该章需要的 XHTML 和脚本。许可、用户选择和隔离结果由[测试宿主](../examples/web/script-context.mjs)通过私有管道提供，不来自书内消息。这不是在线授权服务或通用脚本接口。

| spine 顺序 | 允许时 | 未选择、未验证隔离或只有读取许可时 |
| --- | --- | --- |
| 1 · 固定版式 | `plate.xhtml` 的 640 × 360 视口内执行 `phase.js`，点击后由新月变满月。 | [静态挂载](epub-static.md)优先取 manifest 的 `print.xhtml`，而非原章 `noscript`。 |
| 2 · 流式正文 | `field.xhtml` 外层不执行出版物脚本；只在 `dial.xhtml` 内点击变换月相。 | 静态挂载移除内嵌帧，保留作者 `noscript` 的第 15 天说明。 |
| 3 · 流式 spine 脚本 | 始终禁用，返回 `PublicationRestriction`，没有 `scrolled-doc` 支持声明。 | 无替代，显示 `No static alternative`；点 `Back to contents` 可回到书内目录。 |

## 如何判断隔离与回收

以下为[驱动](../examples/web/script-epub.mjs)在 Linux Chromium 156.0.8078.4 上实测的范围。

- **启用前。** 未验证时请求执行仍走 `UnverifiedIsolation`。同一浏览器进程先用独立对照文档验证来源、嵌套沙箱、存储共享及销毁后重开，再允许样书脚本。真实回环服务只收到普通对照页 `/control`；离线上下文请求 `/offline` 时，浏览器报告 `net::ERR_BLOCKED_BY_CLIENT`。这是请求路由拒绝的结果，不代表仅靠 CSP 或离线开关就能阻断所有联网方式。预检失败不启动脚本。验证通过后还单测许可拒绝 `Denied`。
- **实际打开。** 每次分配新的 `.invalid` 来源，浏览器请求由当前挂载按完整 URL、类型及脚本所属文档在内存中应答。固定版式章节写入 `[localStorage.phase, sessionStorage.day]`，同一打开的流式正文读到 `["full", "15"]`，主应用和同时打开的另一实例均读到 `[null, null]`。内嵌帧仅允许 `allow-scripts`，来源为 `null`，`frameElement` 为空；内部正文增高后，外层正文不变，容器仍为 336 × 110 CSS 像素。
- **脚本结果。** 两个执行上下文在 `DOMContentLoaded` 已取得 `navigator.epubReadingSystem`，与首次读取及点击时为同一对象。`dom-manipulation` 和 `mouse-events` 对应实际 DOM 更新与鼠标事件；`spine-scripting` 仅在固定版式章节为真。特性版本省略或为 `1.0` 才可返回真，未知特性和未测能力为假。驱动用原始 XHTML 的月相文字校验 [CFI 映射](epub-cfi.md)，替换后的 `Full moon` 只能得到 `session` 范围，没有可持久化的源端点。
- **退出。** 消息只接受当前窗口和来源的固定心跳，不提供导航、进度或批注写入。离章清空资源映射、移除帧，原心跳在新章不再有效。撤权、关闭和超时都销毁对应上下文并结束 Rust 进程；离章及撤权后各观察 250 毫秒，原心跳不增长，撤权不影响另一打开。每个脚本挂载默认限时 15 秒，超时对照缩短为 1.2 秒。三种销毁后都用新上下文复用原来源，读到 `[null, null]`。`references: 0` 指宿主交付表已清空，不是浏览器垃圾回收、磁盘擦除或 CPU、内存配额的证明。

不支持任意第三方脚本。未验证其他存储介质或浏览器重启，也未在 Edge、WKWebView、WebView2 或原生后端运行本例；Edge 的原 iframe 结果不能代替本例。此独立宿主不接入通用阅读器，不计入共用静态章节路径的字体、分页、重排、几何命中和重开锚点验收。
