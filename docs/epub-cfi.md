# 从 EPUB 原文恢复选区

在[静态章节](epub-static.md)上使用 [`hebi::epub::cfi::Index`](../src/epub/cfi.rs)。持久记录保存原文坐标，不保存视口、行号、修改后的 DOM 路径或上次的命中矩形。Rust 负责核对原文；宿主负责当前挂载的布局和选区。

[图像章与作者回退章](epub-images.md)用 `Publication::chapter_anchor` 保存章节位置，重开同样由 `Publication::cfi_candidates` 核对。下面的 `Index` 接口只处理主资源文本。

## 生成和核对 Locator

1. 在同一固定快照上取得 `Publication` 和经过访问检查的 `Chapter`。在执行器调用 `Index::new(&publication, chapter, &cancel)`。它重读默认 OPF 和该次出现的原始 XHTML，不从过滤过的标记推断 CFI。索引借用本次章节，卸载、换源或撤权时一起丢弃。
2. 对 `index.text()` 中的 UTF-8 字节边界，调用 `index.point(byte, bias)` 转为 `EpubPoint`。文本按 `Chapter.texts` 顺序拼接，保留 XML 解析后的空白，不另加段落分隔符。已有宿主反查端点时，直接传给 `index.anchor(&start, end.as_ref())`。外部 CFI 先在 URI 层解码一次，再把完整 `epubcfi(...)` 交给 `index.parse(raw)`；成功返回的 `Anchor::Epub` 原样保留该串。
3. `index.locator(identity, anchor, include_context)` 会重新解析并比对两个端点。失败返回 `None`，不要退到同名资源的第一章。仅在允许提取时传 `true`；[保存时的权限裁剪](sidecar.md)仍然适用。宿主把 `Locator::encode()` 的结果作为不透明字节保存，不在 JS 中重编码持久记录。

### 两套坐标的区别

按 [EPUB CFI 1.1 §3.1、§3.4](https://idpf.org/epub/linking/cfi/epub-cfi.html) 的正文子集处理：

- `occurrence` 是含非线性项的零基 spine 序号，`resource` 是清单解析后的成员路径。CFI 从默认 `package` 走到 `spine`、实际 `itemref`，再通过 `!` 进入 XHTML。断言核对的是元素自己的 `id`，不是 `idref`。重复项即使指向同一资源，也有不同 CFI。
- `node_path` 从原文 `html` 开始，逐层按所有子节点的零基下标计数。CFI 则按偶数计元素，奇数计元素之间的字符块。注释和处理指令不切断字符块。例如 `左🌙<!--注释-->Blue` 中 `B` 前的本地偏移是 0，CFI 字符偏移是 3。两者都按 UTF-16 码元计；拒绝代理对内部、越界或非 UTF-16 端点。
- 点用 `[;s=a]` 依附后文、`[;s=b]` 依附前文。裸点没有偏向时默认 `After`；若已保存的点被裁掉方括号，以独立端点字段为准，显式冲突仍拒绝。非空范围使用公共路径和两个相对路径，左闭右开，起点固定 `After`、终点固定 `Before`，不接受额外偏向。
- 只处理同一主 XHTML 正文中带显式字符偏移的点或范围。支持元素 ID 及其 `^` 转义；不猜测文本断言、未知参数、媒体位置、嵌套跳转、跨资源范围、作者回退资源或无法无损反解的边界。解析失败不影响原始记录的保存。

## 从 DOM 反查

在隔离阅读面按 `application/xhtml+xml` 解析 `chapter.xhtml`，装饰前用 [CfiMap](../examples/web/cfi-map.js) 绑定每条源路径和对应的真实 `Text`。`project(start, end)` 建立 DOM Range；`split` 只给宿主主动拆出的片段继承源区间。`read(selection.getRangeAt(0))` 和 `hit(x, y)` 反查源端点。只有 `kind: "source"` 才能送回 Rust 验证。不能映射的文字只返回本会话的 Range；即使选区两端有效，中间被等字串的新节点替换也不能持久化。

每次重建 DOM 都从新的静态挂载重新绑定，按当前帧重新取矩形。示例只接收自带公开对照，不执行出版物脚本，不替代[真实宿主](web-host.md)的隔离、授权和代次检查。未追踪的拆分、元素端点等不作文本位置推断。

## 重开与修订迁移

重新打开原文件，解码保存记录，调用 `publication.cfi_candidates(&saved, &target, &cancel)`，再用 `saved.resolve(&target, &candidates)`。`target` 必须来自本次打开；稳定修订需要可信版本或内容摘要。不要用保存记录本身充当候选。

- 同一文档、相同稳定修订只复核原锚，得到 `Exact` 或 `Missing`。不同文档不能迁移。
- 换修订或仅有临时版本时，在各次出现的源文本中精确匹配前文、引用和后文，再从命中处生成新 CFI。前后文各最多 16 个 Unicode 标量；点引用依附侧的一个标量，范围引用最多 16 KiB。超限或依附侧没有字符时不附上下文。没有上下文或没有命中为 `Missing`，唯一为 `Relocated`，第二处命中（包括重叠和重复章节）即为 `Ambiguous`。
- 扫描按章进行，可能读取整本书。取消、资源不可用或无法完整验证时传播错误，不拿部分扫描结果判定唯一。未经授权不得扫描或交付引用。

## 复验

从仓库根目录运行。第一条只需 Rust；第二条需按 [Web 宿主离线复现](web-host.md)准备 `target/web-test` 下的 Playwright Core 1.64.1、Node.js 和 Chromium。运行器用 `cargo run --locked --example cfi` 在系统临时目录生成 EPUB，结束时移除。最后一条可选，需把 `HEBI_EPUB_EXAMPLES` 指向已打包的 [W3C 四本主样例](m1-fixtures.md)所在目录。

```sh
cargo test --locked --test cfi
node examples/web/cfi.mjs
cargo test --locked --test cfi -- --ignored
```

[Rust 用例](../tests/cfi.rs)核对原串、非 BMP、偏向、错误输入和修订迁移；外部用例逐个重开并核对 20 个源范围。[浏览器运行器](../examples/web/cfi.mjs)从 [Rust](../examples/cfi.rs) 取得两个重复章节，在每次重排后重建映射，反向选中跨节点文字并从首字矩形内调用 `caretPositionFromPoint`。另一个 Rust 进程重新读文件、核对 SHA-256 修订、解析候选和反查端点。成功输出 `CFI: exact reopen`；断言失败时进程非零退出。

Linux、Node.js 24.22.2、无头 Chromium 156.0.8078.4 实测：宽度和字号从 800/16 改到 240/16，再改到 240/26，首字矩形的纵坐标依次为 10、82、207 CSS 像素。重开到 480/20 后为 41；各次均命中同一原文节点的 UTF-16 偏移 56。几何值会随字体和平台变化。浏览器结果仅覆盖自带对照，不代表四本书的排版、字体或其他宿主已通过阅读验收。
