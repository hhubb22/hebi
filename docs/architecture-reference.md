# EPUB 与 PDF 格式支持和读取限制

本页说明 Hebi 解析器接受的输入、返回的结构和默认限额。打开成功只说明已读取所需结构。按需加载的目录、成员或页面仍可能在访问时失败。

两种[解析模式](compatibility.md)共用下列限额和完整性检查。严格模式保留已支持的历史结构。默认兼容模式另接受下述两种 ZIP 标志组合、OPF 版本值 `3.0` 两侧的 XML 空白，以及 PDF 最终 `%%EOF` 后按 ASCII 空白去尾时剩下的一个 NUL 或[单节传统表的单个 LF 错位](pdf-eligibility.md)。坐标和修订摘要始终按原字节计算。

[EPUB 容器与出版物](#epub) · [PDF 引导与页树](#pdf) · [读取上限](#limits) · [错误处理](#errors)

<a id="epub"></a>

## EPUB 2.0.1 与 EPUB 3

### 容器与成员

[`Container::open`](../src/epub.rs) 从文件尾部读取 ZIP 中央目录，检查条目边界和 OCF 标识。支持单卷 ZIP、ZIP64、未压缩成员和 Deflate 压缩成员。文件开头必须是未压缩、无额外字段的 `mimetype`，内容恰为 `application/epub+zip`。容器中还须有 `META-INF/container.xml`。

`paths()` 列出容器路径。`read(path, cancel)` 按需检查本地头、数据边界、输出长度和 CRC。两处头记录的原始标志、方法和名称必须一致。压缩成员从压缩数据起点解码，不能把解压后的偏移直接传给底层字节源。

Stored 允许数据描述符和 UTF-8 标志（掩码 `0x0808`），Deflate 还允许压缩选项（掩码 `0x080e`）。仅在兼容模式下，普通 Deflate 文件及 Stored 的 `mimetype` 可以尝试读取原始标志恰为 `0x0816` 的成员。相同标志的 Deflate 空目录只接受[已核验的空块](epub-hosts.md)。完整解码须消耗全部压缩字节，通过长度、CRC 和预算检查后才交付。加密、其他未知位和未知压缩方法仍被拒绝。详见[双模式对照](compatibility.md#zip-ncx)。

| 输入 | 解释方式 |
| --- | --- |
| OCF 成员名 | 使用区分大小写的 UTF-8 路径，以 `/` 分隔。查找时保留原名，检测重复时做 Unicode 规范化和大小写折叠。 |
| `rootfile` 的 `full-path` | 直接使用容器内成员名。EPUB 2 选择首个媒体类型为 `application/oebps-package+xml` 的 `rootfile`。EPUB 3 要求第一项即为该类型。 |
| 清单中的 `href` | 相对 OPF 路径解析，按段解码一次。拒绝越过容器根目录、编码后的路径分隔符、查询参数和外部地址。 |
| 目录链接 | 相对导航文档解析，分开处理片段标识符。目标必须能对应到 spine 中的出现项。 |

### 阅读顺序与目录

[`Publication::open`](../src/epub/publication.rs) 读取容器描述和包文档，用 `version()` 区分 OPF 版本 `2.0` 与 `3.0`。每个清单项目须有唯一 ID 和解析后的资源路径。spine 至少包含一个线性阅读项。

- `spine()` 包含所有出现项，`OccurrenceId` 从零计数。`reading_order()` 跳过 `linear="no"` 的项目，保留其余项目的原始顺序。
- `progression()` 返回 `Default`、`Ltr` 或 `Rtl`。页面推进方向、文字书写方向和手势映射分别处理。
- EPUB 2 的 `spine@toc` 必须引用清单中媒体类型为 `application/x-dtbncx+xml` 的资源。按 `navMap` 内 `navPoint` 的文档顺序读取首个文字标签和相对 NCX 的 `content@src`，保留嵌套层级。`playOrder` 不改变目录顺序和翻章顺序。
- EPUB 3 使用清单中唯一带 `nav` 属性的 XHTML 导航文档，读取其中的 `epub:type="toc"`。两个版本各用自己的目录，即使包内同时提供两种目录。
- `toc()` 按需返回标签、嵌套深度、出现序号和可选片段。`navigation()` 还返回目录来源。兼容模式可隔离本地坏链接，目录都不可用时按[阅读顺序列出](compatibility.md#epub-目录和局部故障)。资源重复出现时，优先选第一个线性出现项。只有非线性出现项时，选其中的第一项。
- EPUB 2 的 [`guide()`](../src/epub/publication/epub2.rs) 单独读取 `cover`、`text`、`toc`，相对 OPF 解析路径和片段。清单资源位于 spine 之外时，出现序号为空。EPUB 3 返回空列表。
- [`Index::fragment_point`](../src/epub/cfi.rs) 从元素 ID 定位到该元素内或其后的首个非空白文本位置，供宿主建立 CFI。找不到 ID 或后续文字时返回空值。

XML 接受 UTF-8 和带字节序标记的 UTF-16，编码声明须与输入一致，禁用 DTD 解析。详见[编码、旧媒体类型与诊断](epub-legacy.md)。EPUB 2 仅在送入解析器前跳过已识别的 XHTML 1.1 或 NCX 2005-1 外部声明，保留源字节，不取回外部文件，不接受内部子集。[挂载静态章节](epub-static.md)时，缺件可沿作者声明的 `fallback` 查找替代项，局部缺失记录在 `Chapter.missing`。章节资源可还原 IDPF 混淆字体，选面和塑形见[原生文字行](epub-lines.md)，重排、裁剪和跨页见[离散分页](epub-pages.md)。Web 阅读器可显示[单图 SVG 封面](epub-images.md)。完整 SVG 和 MathML 排版仍不支持。

<a id="pdf"></a>

## PDF 引导与页树

### 偏移和修订

[`Bootstrap::open`](../src/pdf.rs) 在开头 1024 字节中查找文件头，从末尾最多 4096 字节读取结尾和 `startxref`。无法解析时返回错误，未提供启发式文件修复。

`header()` 返回文件头的物理位置。`revisions()` 返回从新到旧的逻辑偏移。使用 `physical(Logical(n))` 换算一次即可。`Entry::Direct` 已包含物理偏移，不要再加文件头的位置。

例如，[接入示例](core.md#读取一本书的结构)中的 PDF 从字节 656 开始，`startxref` 为 4248。对应的交叉引用表位于文件字节 4904，直接从 4248 读取会落在错误位置。

| 查询 | 返回值或限制 |
| --- | --- |
| `revisions()` | 沿 `/Prev` 读取交叉引用表或流，检测循环。同一修订中，混合引用的补充流优先于表。 |
| `entry(n)` | 保留最新修订的条目，包括表示对象已释放的 `Free` 项。旧修订中的同号对象不会重新出现。 |
| `object((number, generation), cancel)` | 按对象号和生成号读取非流对象，支持从对象流中取出压缩对象。 |
| `encrypted()` | 表示解析到的 trailer 中存在 `/Encrypt`。锁定时读取正文对象会返回 `Encrypted`。受支持的 PDF 2.0 单修订 Standard R6（AESV3）文件使用[受保护 `Session` 的独立执行器](pdf-standard.md)。 |

[流解码器](../src/pdf/stream.rs)接受未过滤数据，以及由 `FlateDecode` 和 `ASCII85Decode` 组成的[过滤链](../src/pdf/filters.rs)。`FlateDecode` 支持无预测和单通道 8 位 PNG 预测。页面合成支持[路径、Form、基础图像和高亮外观](pdf-graphics.md)。[单页文本层](pdf-glyphs.md)按简单字体字码生成原文字形与命中区域，和[文档文本字段](pdf-text.md)分开解码。

### 页面几何

[`page_tree()`](../src/pdf/pages.rs) 先打开 Catalog 和页树根。`effective_version()` 取文件头版本与 Catalog 中声明版本的较高者。`page_count()` 来自根节点的 `/Count`，未访问的子树不会全部展开。

`page(index, cancel)` 按从零开始的索引查找目标页，检查访问路径上的父子引用，解析继承属性。返回页对象引用、`MediaBox`、`CropBox`、旋转角度和资源字典。缺少 `CropBox` 时使用 `MediaBox`。旋转角必须是 90 度的整数倍，返回值归一到 0、90、180 或 270 度。

<a id="limits"></a>

## 读取上限

两种格式各自接收 `Limits`。下表列出 `Default::default()` 的配置。修改单项上限时，还要为并发读取、解码和在途像素预留[会话预算](architecture.md#资源预算与取消)。

| 格式 | 字段 | 默认值 | 计量范围 |
| --- | --- | ---: | --- |
| EPUB | `directory_bytes` | 16 MiB | ZIP 中央目录 |
| EPUB | `entries` | 100,000 | ZIP 中央目录条目数 |
| EPUB | `compressed_bytes` | 64 MiB | 每个成员的压缩字节数 |
| EPUB | `output_bytes` | 64 MiB | 每个成员解压后的字节数 |
| EPUB | `expansion_ratio` | 256 | 成员输出大小与压缩大小的最大倍数 |
| PDF | `revisions` | 64 | 修订链长度 |
| PDF | `entries` | 250,000 | 跨修订累计的交叉引用条目数，包含被覆盖项。也限制页数和页树遍历。 |
| PDF | `section_bytes` | 4 MiB | 分别限制读取窗口、每级过滤器的输入和输出，以及每页的编码数据总量和保留的流字典总量 |
| PDF | `decoded_bytes` | 16 MiB | 每次读流或读页时各级过滤器的累计输出。未过滤流计一次，重复引用逐次计入 |

出版物解析还单独限制每个 XML 输入为 4 MiB、最多 100,000 个节点，并检查嵌套深度。读取页树时最多沿目标路径处理 64 层分支。上述约束与 `MemorySource::from_file` 的整文件复制上限相互独立。

<a id="errors"></a>

## 错误处理

| 错误 | 建议检查 |
| --- | --- |
| `InvalidZip`、`InvalidContainer`、`CorruptMember` | 核对 ZIP 边界、首个成员、容器描述和成员完整性。 |
| `InvalidPath`、`DuplicatePath`、`MissingMember` | 检查路径大小写、规范化冲突和清单引用。 |
| `InvalidPublication` | 检查 XML、清单、spine 和导航文档的结构。 |
| `UnsupportedVersion` | 检查 OPF 版本或 PDF 文件头与目录的版本声明。当前接受 OPF 2.0、3.0、PDF 1.0 至 1.7 和 2.0 的版本标记。版本检查通过后仍需逐项检查能力。 |
| `UnsupportedFlags` | 严格模式拒绝两种已知的 `0x0816` 组合。按成员偏移、方法和标志核对 ZIP 两处头记录。 |
| `EarlyStartxref`、`RevisionConflict` | 分别表示传统表前的 LF 错位和修订末节与最后指针冲突。后者在两种模式下都拒绝。 |
| `VersionPadding`、`TrailingNul` | 严格模式分别拒绝 OPF 版本值外的空白和 PDF 末尾的单个 NUL。 |
| PDF 的 `Bounds`、`Cycle`、`Invalid` | 先核对页索引和偏移单位，再检查修订链、父子引用和对象生成号。 |
| `LimitExceeded`、`Limit` | 分别核对 EPUB 或 PDF 上限。先定位超限对象，避免无限制地重试或增大预算。 |
| `Unsupported`、`Encrypted` | 区分不支持的编码、过滤器与加密输入。不要将这些错误视为文件损坏。 |

底层读取失败分别包装为 `epub::Error::Source` 和 `pdf::Error::Read`。取消后重试需使用新令牌，源变化后应放弃旧快照并[重新打开](core.md#从打开到显示)。
