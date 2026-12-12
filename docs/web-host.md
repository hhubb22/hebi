# Web 宿主示例

用无头浏览器验证两件事。缩窄视口后，隔离章节中的锚点仍命中同一段文字。Worker 将 [Rust 绘制的像素](cpu-raster.md)交给 Canvas 后，所有缓冲都能归还。

## 运行示例

从仓库根目录运行。需要 [Rust 工具链](../CONTRIBUTING.md#本地开发)、Node.js、npm 和已安装的 Microsoft Edge。Playwright Core 只装在构建目录中。运行器在回环地址的临时端口提供五个固定资源，结束时关闭浏览器和服务。已安装 Google Chrome 时也可设置环境变量 `HEBI_BROWSER=chrome`。

```sh
rustup run 1.100.1 cargo build --locked --release --target wasm32-unknown-unknown --example web_cpu
npm install --prefix target/web-test --ignore-scripts --no-audit --no-fund playwright-core@1.56.1
node examples/web/run.mjs
```

[运行器](../examples/web/run.mjs)输出浏览器版本、宽窄视口下的两个 DOM 矩形和 Worker 结果。检查第二个矩形的纵坐标是否增大，以及 `verifiedPixels: 4096` 和 `held: 0`。断言失败或等待消息超过十秒会以非零状态退出。

若提示找不到 `web_cpu.wasm`，检查第一条命令是否构建了 `web_cpu` 示例，并确认 Cargo 将文件输出到了 `target/wasm32-unknown-unknown/release/examples/`。若自定义了 `CARGO_TARGET_DIR`，为第一条命令加上 `--target-dir target` 后重跑。

## 资源隔离与像素交接

- [主线程](../examples/web/probe.js) 为每个视图建立独立 MessageChannel。宿主只接受当前通道、打开实例、快照、授权代次、spine 出现序号和资源 ID 对应的请求。验证越界资源名、过时授权和旧 iframe 结果被拒绝。
- [隔离帧](../examples/web/reader.html) 只运行固定适配脚本。沙箱不允许同源访问，CSP 默认拒绝资源加载，出版物文字只创建文本节点。实测帧的来源为 `null`，读取父文档被拒绝。以合成章节的节点路径和 UTF-16 半开区间建立 Range，锚点之前含非 BMP 字符。缩窄视口后仍须命中同一段文字，矩形须换行，旧布局代次不可提交。跨进程 iframe 可能先收到查询再完成尺寸变更，因此在子帧内用 ResizeObserver 等待实际宽度。
- [Worker](../examples/web/worker.js) 分两次调用 [Rust WASM](../examples/web_cpu.rs) 绘制 64 × 32 的 RGBA8 瓦片，每次只允许一个在途租借。WASM 线性内存中的像素先复制到可转移的 ArrayBuffer，原表面立即显式释放，重复释放必须失败。主线程写入 Canvas 后转移归还，双方验证转移后原缓冲长度为零。
- 改变布局代次后丢弃旧瓦片并回收缓冲。持有另一张待提交瓦片时执行 Worker.terminate()，替换执行器后再处理旧结果，禁止提交或将旧缓冲归还给新执行器。新执行器需独立完成两张瓦片并复用归还的缓冲。逐像素比对 64 × 64 的固定蓝色方块与透明背景，确认没有剩余宿主租借。

## 如何解读输出

视口从 760 缩至 160 CSS 像素时，锚点可能从 `[397.96875, 4, 48, 16]` 变为 `[0, 76, 48, 16]`。矩形依次表示相对视口的横坐标、纵坐标、宽度和高度。字体度量会影响具体坐标，判断重排时应比较纵坐标并核对文字。

示例使用固定文本、受控资源和固定绘制命令。它覆盖浏览器桥接与调度，尚未接入完整 EPUB 渲染、受保护内容授权服务和持久定位协议。回收计数反映应用持有的引用，不能用于推算浏览器的垃圾回收时间。Firefox、Safari 和移动端仍需独立验证。

## 出版物脚本隔离测试

**阅读器只显示静态内容。** 两个浏览器都能在移除 iframe 时停止样例心跳并取消图片请求，但撤权和关闭没有清除来源存储。分配新端口可以隔开两次打开，不能证明旧数据已删除。上例的 `null` 来源也不能满足两个 spine 文档共享独立来源的要求。以下测试仅运行固定脚本，未验证授权 EPUB、作者回退或 `navigator.epubReadingSystem` 的运行时行为。

### 离线复现

从仓库根目录运行[独立入口](../examples/web/script-host.mjs)，无需 WASM。使用 Node.js 24.22.2、Playwright Core 1.64.1。以下安装命令只读 npm 缓存并写入 `target/web-test`，与上面的静态示例使用不同版本。若缓存缺失，需事先备好对应包和浏览器；不要移除 `--offline`。默认使用 Playwright 已安装的 Chromium Headless Shell。

```sh
npm install --prefix target/web-test --offline --ignore-scripts --no-audit --no-fund https://registry.npmjs.org/playwright-core/-/playwright-core-1.64.1.tgz
node examples/web/script-host.mjs
```

已安装 Edge 的 Windows 环境可用 PowerShell 运行同一入口：

```powershell
$env:HEBI_BROWSER = 'msedge'
node examples/web/script-host.mjs
```

[测试宿主](../examples/web/script-host.js)与[固定文档](../examples/web/script-document.js)仅使用 `127.0.0.1`。四个临时端口分别代表主应用、同一用户的两个打开实例 A 和 B，以及接收对照请求的 `witness`。没有请求拦截器。`requests`、`failures` 是浏览器事件，`received` 是各服务实际收到的请求，两者须分开看。输出 `STATIC ONLY` 且退出码为 0 表示复现下表，**不是脚本能力通过**。断言不符或单次等待超过 10 秒时退出码非零，先核对版本、CSP 事件和请求记录。

### 支持矩阵

Linux Chromium 156.0.8078.4 和 Windows Edge 159.0.4402.55 均为无头模式，各连续三次得到相同结论。端口和心跳总数随运行变化。

| 条件 | 两端实测 | 结论 |
| --- | --- | --- |
| 默认关闭 | 未传测试授权时只显示静态替代文本，子帧数和 A、B 收到的请求数均为 0。 | 样例可用 |
| 打开实例 | A 的两帧使用 `allow-scripts allow-same-origin`，第二帧读到第一帧的正文和两个存储标记。B 读不到 A 的 DOM，B 和应用均未读到 A 的标记。三帧读取应用 DOM 均报 `SecurityError`。 | 本次不同端口可隔离 DOM 和 Web Storage，未验证长期来源分配 |
| 嵌套容器 | 仅允许 `allow-scripts`，来源为 `null`，`frameElement` 为空。读取父文档、另一 spine、主应用的 DOM 均被拒绝。内部画布扩大到 1024 × 512 后外层正文不变，容器客户区仍为 180 × 90 CSS 像素。 | 仅限该容器样例 |
| 消息与清理 | 宿主核对消息窗口、来源、授权标记及限定长度的心跳字符串。用第二帧的绑定检查同源第一帧的真实消息，宿主拒绝接收。撤权 A、关闭 B 均先使旧消息失效，再移除对应帧；各观察 300 毫秒，原始心跳均不再增加。两笔在途图片均报 `net::ERR_ABORTED`，服务端挂起数依次为 2、1、0；撤权 A 时 B 继续心跳。 | 样例可用；不代表真实授权服务或内存回收时限 |
| 元素和 API | A 的同源图片加载成功；异源图片及经同源 302 转向对照端的图片均报告 `csp`。`fetch` 触发 `connect-src`，未在浏览器请求列表出现。 | 所测请求受限 |
| 子帧自身导航 | 点击两条文档链接：直接导航和经同源 302 导航均触发主应用 `frame-src`。A 收到两种 302 的首跳，`witness` 全程只收到一次顶层 `/control`，没有收到来自测试子帧的请求。 | 仅验证这些回环路径，未证明所有联网方式均可阻断 |
| 存储生命周期 | 顺序为 `[localStorage, sessionStorage]`。撤权 A 后在同一标签页复用原来源读到 `['/first', '/first']`。关闭 B 和原标签页后，在同一浏览器上下文的新标签页复用 B 来源读到 `['/other', null]`。 | **阻断**：不允许持久化时不能只靠移除 iframe 或更换来源 |

`worker-src`、表单、弹窗和下载限制在此仅有策略配置，未验证实际行为。未测 Service Worker、Blob URL 撤销、其他存储介质、浏览器重启、其他浏览器内核及移动端。按[宿主与权限](architecture.md#宿主与权限)的要求，受限路径仍需静态替代，不能据此声明支持 spine 或容器级出版物脚本。
