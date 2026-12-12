# 从 EPUB 挂载一个静态章节

浏览器、WebView 和原生后端都从 [Publication](../src/epub/publication.rs) 取得阅读顺序，共用同一份 UTF-8 XHTML、正文源路径与包内资源。`Container::read` 返回未经处理的出版物字节，不能直接接到内容请求上。

## 接入多视图会话

使用[阅读会话](navigation.md)时，执行器调用 `Content::read(&job)`，把 `Input::Epub(input)` 中的结果送回提交队列。每次交付正文或资源时都要调用 `reader.chapter(view_id, &input, now)`，用完整 URL 查询返回的 `Chapter.assets`。视图不符、重绘、翻页、关窗或撤权后取不到旧章。跨队列保留章节时，须将它计入在途预算并持有独立租借。宿主仍需执行下述表面隔离与缓存清理。

## 单独使用 StaticView

1. 使用与当前 `Session` 绑定的固定源打开 `Container` 和 `Publication`。到达 `Ready` 后，每个视图调用一次 `publication.static_view(access)`。公开打开用 `Access::Public(&session)`；凭许可打开用 `Access::Licensed { session, lease, now }`，每次调用都要传当前单调时钟值。
2. 在执行器调用 `view.mount(access, occurrence, &cancel)`，取得 `MountId`。只读取目标章节、所需回退和它直接或经样式引用的资源。提交时调用 `view.chapter(access, id)`，按 `application/xhtml+xml` 解析 `xhtml`，不要当作 HTML 片段插入主文档。
3. 在隔离表面禁用脚本、网络、文件访问与自主导航。截获 `hebi-resource:` 请求，按**当前视图与挂载**调用 `view.resource(access, id, url)`，完整匹配 URL，按返回的 `media_type` 交付字节，不嗅探类型。拒绝其他地址，不把原始包路径当作授权。桥接时还要核对消息来源，不能只信 URL。若转换为 Blob URL，宿主负责限制生命周期并撤销。
4. 切章会先释放本视图的旧挂载，包括新章加载失败的情形。离开阅读面调用 `view.unmount()`。换源、关闭或撤权时销毁表面、视图和宿主缓存；旧代次不能凭新许可继续使用。接口只能阻止后续交付，不能撤回宿主已复制的字节。

`Chapter.occurrence` 是包括非线性项的零基 spine 序号；`path` 是实际选中的 XHTML 成员名。进度要按出现序号区分，不能只用文件名。`texts` 的 `path` 从原文 `html` 元素开始，逐层取零基子节点下标，空白和注释也计数。已删节点用空注释占位。`data-hebi-link` 是 `links` 数组下标：纯片段留在本次出现，显式路径取首个线性出现，没有线性项才取非线性项。抵达后按解码后的 ID 查询 `fragments`。

## IDPF 字体只在章节资源路径上还原

`Publication::open` 读取可选的 `META-INF/encryption.xml`。只支持 `http://www.idpf.org/2008/embedding` 声明的包内 SFNT 字体。`CipherReference` 按容器根目录解析，规范化后必须指向清单中的字体。越界和未声明路径返回 `InvalidPath`，重复登记返回 `DuplicatePath`，其他方案或非字体资源返回 `UnsupportedEncryption`。IDPF 混淆不授予访问权，也不代表支持 Adobe 变体或 LCP。

挂载时先完成 ZIP 解包与校验，再按[包唯一标识](../src/epub/publication/obfuscation.rs)还原已声明字体的前 1040 字节，短文件处理全部字节。未声明字体、其他资源和原件不变。还原后须能解析字形映射和轮廓表，否则该资源记录 `Missing::ObfuscatedFont`，不交付损坏数据。实际选面和字形命中见[原生文字行](epub-lines.md)。

## 支持边界

- `progression` 不改变逻辑阅读顺序。`layout`、`spread` 采用包级默认值和 itemref 覆盖，`slot` 只提示合成槽位。预分页 XHTML 需要正整数宽高的 `viewport`。本接口不做分页、字形绘制、CFI 或显示确认。
- 仅接受包内相对路径与清单声明的类型。支持常见正文元素、`img`、头部样式表、内联声明、简单选择器与 `@font-face`。保留书写模式、文字朝向等排版声明，包括 `-epub-` 前缀。CSS 的单个 `url()` 相对于所在 XHTML 或 CSS 解析。不支持 `@import`、嵌套规则、多源字体、CSS 转义与任意函数。未知元素、属性和声明可能被丢弃。
- 普通 PNG、JPEG、GIF、WebP、TrueType/OpenType、WOFF、WOFF2 仅检查类型与文件头，解码仍须限额。未实现 SVG 或 MathML 排版。声明 `scripted` 的章节优先走 manifest 回退，没有时要求正文 `noscript`；不运行出版物代码。
- 缺件或能力不足时，沿作者的 `fallback` 最多检查 8 项并检测环路。章节不可用返回 `chapter::Error::Unavailable`，宿主可调用 `publication.toc(&cancel)` 返回目录。局部资源缺失见 `Chapter.missing`。损坏、取消、源变化和超限不靠回退掩盖。除容器与 XML 限制外，单次挂载对成员大小、路径和引用等合计扣减 16 MiB，最多 256 个资源和 256 个缺失条目；这不是进程峰值内存保证。

## 复验

从仓库根目录运行 `cargo test --locked --test epub`。按[离线样例说明](m1-fixtures.md)准备完整语料后，运行 `python -B scripts/verify_m0.py`。脚本在临时目录打包 7 本基线书和 7 本章节对照。[测试](../tests/epub.rs)核对正文源路径、RTL、重复 spine、前缀样式、字体、固定版式和作者回退。需要重开选区时另见 [CFI 与 DOM 映射](epub-cfi.md)。

`ocf-font_obfuscation` 应还原出与普通 Lobster.ttf 摘要相同的字体。单字 `T` 的字形编号为 51，行首 `Th` 塑形后为编号 152 的连字，覆盖两个 UTF-16 码元。`ocf-font_obfuscation_bis` 故意更换了包标识，同一份字体应被拒绝，不能把替代字体计为还原成功。
