# PDF 文本字段、目录和结构关联

阅读器从同一个 [Bootstrap](../src/pdf.rs) 按需读取文档字段。页对象用 `(对象号, 代次)` 表示，不是显示页码。以下方法接收同一快照上的 `Cancellation`，不解释页面内容流中的字体字码。

| 需要的数据 | 调用与结果 |
|---|---|
| 文档标题和作者 | `pdf.info()` 只给出 trailer 的 `/Info` 引用；`pdf.document_info(&cancel)?` 读取[标准字段](../src/pdf/text/fields.rs)。无 `/Info` 返回 `None`，缺失的字段不以文件名补齐。 |
| 大纲跳转 | `pdf.outlines(&cancel)?` 按 `/First`、`/Next` 保留层级和同级顺序。读取 `/Dest` 或本地 `/GoTo` 的 `/D`，`destination.syntax` 保存目标值语法。显式 `/XYZ` 另给出页引用和 `left`、`top`、`zoom`，其中 `null` 为 `None`，数值 `0` 为 `Some(0.)`。命名目标不展开，不执行动作。 |
| 批注文字 | 用 `pdf.page_tree(&cancel)?.page(index, &cancel)?.reference` 取得从 0 起第 `index` 页的引用，传给 `pdf.page_annotations(page, &cancel)?`。`contents`、`title`、`subject` 分别来自 `/Contents`、`/T`、`/Subj`。`rect`、`quads` 保留默认用户空间坐标和原顶点顺序。`normal_appearance` 仅记录间接 `/AP /N`，不绘制外观或选择状态。 |
| 图形替换文本和描述 | `pdf.structure_tree(&cancel)?` 返回[结构树](../src/pdf/text/structure.rs)。按 `children` 遍历 `/K`；元素的 `actual_text` 用于文本抽取，`alt` 是供无障碍呈现的描述，二者不互相填补。没有 `/StructTreeRoot` 返回 `None`，不根据页面或字形猜测结构锚。 |

## 原字节和展示文字

[TextString](../src/pdf/text.rs) 同时给出对象读取层返回的 `token`（含定界符）、解除 PDF 字面量转义或十六进制表示后的 `bytes`（含 BOM）、`encoding` 和展示用的 `text`。对于解密后重新编码的对象，`token` 不是文件中的密文字节。直接调用 `TextString::parse(token, version)` 时传入完整的单个字符串和页树的 `effective_version()`。

先处理嵌套括号、八进制转义、换行和续行，十六进制末尾的单个半字节补低位 0。`FE FF` 开头按 UTF-16BE 解码；有效版本至少为 2.0 时，`EF BB BF` 开头按 UTF-8 解码；其余按 PDFDocEncoding 解释，不猜测无标记 UTF-8。展示文本不含起始 BOM 和成对 `ESC` 分隔的语言标识，不正规化、不删除变体选择符或双向控制符。内容流的 `Tj`、`TJ` 字节必须走字体映射，不能调用这个接口。

## 结构和失败边界

`StructureKid::MarkedContent { page, mcid }` 表示页内容范围的标记。页来自元素的 `/Pg` 或 `/MCR` 自身的 `/Pg`。用该页的 `/StructParents` 查 `/ParentTree` 数字树，再按 `mcid` 取数组项；必须回指当前结构元素。该检查不能替代在内容流中定位实际图形。当前不解析 `/OBJR` 或另带 `/Stm` 的 `/MCR`，遇到这些项返回 `Unsupported`。

未闭合字符串、非法 Unicode、未定义的 PDFDocEncoding 字节、缺失的大纲标题或不一致的反向结构引用会使本次读取失败，不用替换字符或部分结果掩盖错误。树遍历限制为 64 层，重访树节点返回 `Cycle`。每次调用按 `Limits.entries` 限制条目数，按 `decoded_bytes` 累计对象值、解析出的字段及文本字节，重复引用重复计费；对象流另沿用共享解码预算。超限返回 `Limit`，取消返回 `Read(Cancelled)`。

## 复现

在仓库根目录运行[集成测试](../tests/pdf_text.rs)。第二条命令要求按[样例导入说明](m1-fixtures.md)准备 PDF Association 的两份原件，默认测试不需要外部文件。

```sh
cargo test --locked --test pdf_text
HEBI_PDF_EXAMPLES="$PWD/knowledge/data_room/raw/pdf/pdf20examples" cargo test --locked --test pdf_text -- --include-ignored
```

- `PDF 2.0 UTF-8 string and annotation.pdf`：页对象 5 上的高亮 2 显示「ไฮไลต์ข้อความ」，保留四边形和外观 3 的引用，没有结构树。
- `pdf20-utf8-test.pdf`：标题末字为 U+20000；大纲 9、10、11 都指向页对象 12，纵坐标依次为 769、717、736，保留 U+202A、U+FE0F 和换行。结构路径 `7 → 13 → 24` 对应 MCID 4，反向树为 14；内容流 15 的该标记包含 `/Im0 Do`。分别核对 `/ActualText` 与 `/Alt` 的完整字节和文本。

以上核对对象和内容标记，不代表已验证屏幕渲染、点击命中或宿主跳转。样例来源和走查范围见[阅读样例和宿主验收](m1-fixtures.md)。
