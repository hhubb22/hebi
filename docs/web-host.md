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
