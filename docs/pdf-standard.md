# 授权读取 PDF Standard R6

宿主在受保护的 `Session` 执行器上使用 [`pdf::standard`](../src/pdf/standard.rs)。这条路径单独处理加密 PDF；通用阅读器的 `Document::load` 不接受已解锁的文档。公开 PDF 仍走[普通阅读会话](navigation.md)。

## 从锁定到显示

1. 宿主为一次 `Open` 绑定固定源。用 `Bootstrap::open` 读取文件头、交叉引用和 trailer。`encrypted()` 表示文件声明了加密，不能用来判断当前许可。发现加密时向 `Probe` 回报 `Outcome::Protected`，等会话进入 `Locked`。此时尝试读取正文对象、页面流或对象流会得到 `pdf::Error::Encrypted`。
2. 用户要求打开时发送 `Unlock`。把本次 `RequestGrant` 的 `Effect`、宿主 `Provider`、显式角色 `Credential::User` 或 `Credential::Owner` 和取消信号交给 `Bootstrap::request_access`。宿主核对 `instance` 和 `source`，只借出本次请求所需的凭据，不把它放入事件、日志或存储。失败重试时从同一固定源重新引导。
3. 在会话串行队列上用当前单调时钟和 `Policy` 调用 `Pending::complete`，将回调事件交回会话。即使许可被拒绝也要处理返回的 `Output`。只有成功取得 `LicensedPdf` 才能响应 `LoadRoot`。在 `decode` 的可信工作函数中读取页树，成功后回报 `RootReady`。
4. 在 `decode` 中读取[文本字段](pdf-text.md)或[绘制瓦片](pdf-graphics.md)，只返回受当前许可约束的 `Protected<T>`。工作函数不得写屏、落盘或外发数据。在显示或索引真正提交时用 `lease().deliver` 复核当前会话、时间、结果和目的地。复制、导出和批注等操作也必须在各自提交点检查权限，不能借用显示许可。
5. 到期或撤权时停止工作，销毁表面和缓存，把 `LicensedPdf::revoke()` 返回的事件交回会话。重开或重新授权后，旧结果即使来自同一个文件也不能交付。宿主负责清理自己复制的内容和凭据；库不会回收已交付的副本。

## 支持范围和权限

只接受文件头为 PDF 2.0、单修订、非混合交叉引用、`/Encrypt` 指向未压入对象流的独立字典、`/Standard`、`V=5`、`R=6`、256 位、字符串和流都使用 `StdCF/AESV3`、元数据加密的配置。角色凭据限 0 至 127 字节可打印 ASCII。交叉引用流不解密；页面流先解密再按过滤链解码；对象流按整个流处理一次。直接对象里的字符串解密后用十六进制语法交给解析器。

不支持公钥、旧版处理器、单独的嵌入文件过滤器、显式 `Crypt` 或签名处理。不支持的配置、错误凭据和损坏的权限数据分别报告 `UnsupportedScheme`、`Denied` 和 `Corrupt`。`/Perms` 校验不保证整个文档的完整性。

两种角色都受宿主授权、构建、宿主能力、出版物策略和用户选择的共同限制。User 还要按 `/P` 收窄：复制位控制复制、索引、OCR 和导出，批注位控制独立批注。Owner 不受这两位限制，仍不能扩大宿主许可。两种角色均禁用脚本和修改原件。OCR 另需授权区域；[保存批注](sidecar.md)仍需满足存储要求，禁止提取时移除原文上下文及可能带原文的目标字段。

## 离线复验

在仓库根目录运行 `cargo test --locked --test pdf_standard`。三项[测试](../tests/pdf_standard.rs)使用自建的两份 CC0-1.0 文件：`page-r6.pdf` 直接存放信息字典，`objects-r6.pdf` 把它放入对象流。两种角色都应读到同一标题并画出蓝色矩形，边界相邻两像素分别为白、蓝。另核对权限收窄、拒绝、到期、撤权、重开和批注快照。测试只使用公开合成数据，不要求真实凭据，也不验证宿主密钥库、崩溃转储或系统缓存的清理。

按 [Web 宿主说明](web-host.md#浏览器复验)构建 WASM、准备浏览器，再执行 `node examples/web/pdf-controls.mjs`。[单页预览](../examples/web/standard.rs)用独立 Worker 读取上面两份文件，解码后保留瓦片，收到 `present` 才按显示许可交付。两种角色均在 200×300 的 Canvas 上显示蓝色矩形；User 禁止建索引，Owner 只在内存中索引标题的两个词。撤权时宿主立即清空画布，执行器销毁文档、瓦片和索引。另在解码与 `present` 之间撤权，检查迟到请求只返回 `stale`、没有像素。测试检查当前来源没有 IndexedDB 数据库，控制台无原文或角色凭据。普通文件选择器不接受加密 PDF。

如需重建，在已安装 `pikepdf==10.18.4` 的环境中执行 `python -B tests/fixtures/m1/standard.py`。[生成器](../tests/fixtures/m1/standard.py)会覆盖两份文件并独立复读。随机盐和初始化向量每次不同，按内容和权限复验，不比较文件摘要。
