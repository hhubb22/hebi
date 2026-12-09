# Hebi 阅读器核心库架构规范

| 文档属性 | 值 |
|---|---|
| 版本 | `v2.0` |
| 状态 | `Baseline (Frozen Product Constraints)` |
| 适用范围 | Rust 2024 核心库及宿主适配。EPUB 3 / PDF 1.7、2.0。首发 Web、iOS、Desktop，包含墨水屏能力配置。 |
| 证据约定 | **已验证**指仓库内规范正文、书签或样例所支持的事实，文中注明证据类型。**设计**指 Hebi 的实现约束与验收门槛。**待核验**指缺少对应原文、夹具、宿主能力验证或产品参数的事项。 |
| 强度约定 | **MUST / SHOULD / MAY** 保持 EPUB 规范措辞及条件；**SHALL / SHOULD / MAY** 保持 ISO 义务。在冻结决策、契约与里程碑中，「必须」表示 Hebi 产品约束，适用阶段以 M0–M3 为准。 |
| 定位约定 | EPUB、CLReq、UAX #14 的 `#id` 在本地归一化文件中按 `[#id]` 搜索；Microsoft Typography 用 PDF 文件页。ISO 页码依次为「印刷页 / 从 1 起算的 PDF 文件页」，并附节号或表号。书签证据只支持定位，ISO 版本之间按标题与内容对照。EPUB 样例以用例 ID、文件和行号定位，PDF 样例以文件名、对象号和偏移定位。 |
| 仓库现状 | `Cargo.toml` 声明 Rust 2024 单 crate。核验时 `src/lib.rs` 只有一个 LF（`0A`），即一行空行。以下 crate、能力及测量目标均为基线设计。 |

## 目录

1. [冻结决策](#frozen)
2. [规范义务与语义边界矩阵](#normative)
3. [上游实现报告与统计口径](#evidence)
4. [架构决策记录](#adr)
5. [分层架构与 crate 拓扑](#topology)
6. [核心 Rust Trait 与 IR 契约](#contracts)
7. [专项设计](#designs)
8. [M0–M3 与验收预算](#milestones)
9. [14 个本地样例走查](#fixtures)
10. [待核验事项与补证计划](#gaps)
11. [本地来源入口](#sources)

<a id="frozen"></a>

## 1. 冻结决策

| 决策 | 约束 |
|---|---|
| 平台 | 首发 Web、iOS、Desktop。墨水屏是必须支持的设备能力配置。Android 是发布后的扩展目标。 |
| EPUB | Rust 持有出版物、资源、阅读顺序、定位和授权模型。M1 以 Web 宿主浏览器与 iOS/Desktop 宿主 WebView 排版；原生 Rust 后端先满足墨水屏最小能力，再按同一夹具、锚点和资源预算逐步扩大范围。 |
| PDF | 解析、解密算法实现、图形解释、CMS 与 CPU/GPU 栅格化走纯 Rust 路线。GPU 驱动、平台表面和宿主证书凭据属于 I/O 边界。发布路径共享同一个 PDF 文档和成像模型。 |
| 高级能力 | EPUB 脚本、DRM、OCR、印刷级软打样都进入强制交付范围。脚本受宿主能力、用户授权和安全策略约束。DRM 适配 LCP、自定义授权及 PDF 安全处理器。OCR 必须具备离线可接入路径；软打样必须支持 ICC v2/v4、输出意图与 ISO 18619 BPC。 |
| 批注写回 | M1 发布 sidecar 批注。M2 落地原生 PDF 增量回写的受控路径，M3 完成权限、签名、并发与跨宿主验收。 |

<a id="normative"></a>

## 2. 规范义务与语义边界矩阵

### EPUB、流式排版与 FXL

| 语义 | 已验证的 EPUB 3.3 义务和条件 | 设计边界 |
|---|---|---|
| 封装和发现 | 容器须有 `META-INF/container.xml`。阅读系统 **MUST** 支持指定 ZIP64 版本并将 ZIP 加密视为错误。OCF ZIP **MUST** 只用存储或 Deflate，**MAY** 使用指定 ZIP64 扩展，**SHOULD** 仅按需要使用；ZIP 加密 **MUST NOT**。创作者 **MUST** 将未压缩、未加密的 `mimetype` 放首位。OPF `package@version` **MUST** 为 `3.0`。阅读系统默认 **MUST** 用首个 rootfile，具备选择机制时 **MAY** 选其他。［`epub-33 #sec-container-metainf-container.xml, #confreq-zip-comp, #confreq-zip-64, #confreq-zip-enc, #sec-zip-container-mime, #attrdef-package-version`；`epub-rs-33 #container-default-rendition, #confreq-zip-64, #confreq-zip-enc`］ | 共享字节源、预算、资源句柄。EPUB 独占 ZIP、资源 URL、rootfile、OPF、manifest、导航和回退链。 |
| 阅读顺序 | 阅读系统 **MUST** 渲染 spine 定义的顺序。默认遍历 **MAY** 跳过非线性项，激活该项链接时 **MUST** 渲染目标或指定 fallback。线性重复引用 **MUST NOT** 跳过、UI **MUST** 区分，普通超链接命中时 **MUST** 指向线性顺序中的第一次出现。缺省 PPD **MUST** 视为 `default`，此时系统可选方向；显式方向时 **MUST** 忽略预分页 XHTML 推导出的方向。作者可用 CSS 改变局部书写方式（**MAY**）。［`epub-rs-33 #confreq-rs-spine-order, #confreq-rs-spine-nonlinear-activation, #confreq-rs-pkg-duplicate-item-rendering, #confreq-rs-pkg-duplicate-item-ui, #confreq-rs-pkg-duplicate-item-hyperlink, #confreq-rs-spine-progression-default, #confreq-rs-spine-progression-pre-paginated`；`epub-33 #attrdef-spine-page-progression-direction`］ | `SpineOccurrenceId` 与资源 ID 分开。连续阅读与跳转各有解析规则。 |
| 流式和 FXL | 无全局声明时 **MUST** 用 reflowable，该模式 **MAY** 动态分页。FXL **MUST** 每 itemref 一页，合成跨页相邻槽 **MUST NOT** 有间隙。XHTML **MUST** 由 viewport 建 ICB 并裁剪；SVG **MUST** 按 SVG 对应规则建 ICB。左右槽位只在合成跨页时适用，单项条款写 **SHOULD** 对应左/右，后续 **MUST** 遵守两类 spine 项的槽位要求、且 **MUST** 优先于 CSS `page-break-before`。默认 spread 为 auto，可按显示面积策略启用；`none` **MUST NOT** 合成。［`epub-rs-33 #layout-default, #def-layout-reflowable, #def-layout-pre-paginated, #layout-pre-paginated, #confreq-fxl-rs-xhtml-icb-def, #confreq-fxl-rs-xhtml-icb, #confreq-fxl-rs-svg, #page-spread-left, #page-spread-right, #page-break-precedence, #page-spread-flow, #fxl-spread-default, #def-spread-auto, #def-spread-none`］ | 流式生成随布局变化的片段，FXL 先用文档设计空间布局再缩放；合成器决定槽位，空槽无需内容锚点。 |
| CSS、字体、SVG、MathML | 有 viewport **MUST** 用 CSS 视觉渲染 XHTML；CSS 正式定义和声明于 `@font-face` 的 TrueType/OpenType/WOFF/WOFF2 **MUST** 支持；前缀属性 **SHOULD** 支持。独立/嵌入 SVG **MUST** 处理，有 viewport **MUST** 视觉支持 SVG CSS，SVG 属性索引 **SHOULD** 支持；对按引用嵌入 **MUST NOT** 应用外层 CSS，对内联包含 **MUST** 应用相应 CSS。Presentation MathML **MUST** 能处理，有 viewport **MUST** 可视渲染；`annotation-xml` 内 Content MathML **MAY** 渲染。脚本整体 **SHOULD** 支持，各场景另有条件。［`epub-rs-33 #confreq-rs-epub3-css, #confreq-css-rs-support, #confreq-css-rs-fonts, #confreq-css-rs-prefixed, #confreq-svg-rs-behavior, #confreq-svg-rs-css, #confreq-svg-rs-css-properties, #confreq-svg-rs-css-embed-ref, #confreq-svg-rs-css-embed-inc, #confreq-mathml-rs-behavior, #confreq-mathml-rs-render, #confreq-mathml-rs-anno, #confreq-rs-scripted`］ | EPUB 独占 DOM/CSS、嵌入作用域和排版语义；共享字体、几何及绘制原语可供自研后端使用。 |

### PDF 固定页面和共享能力

| 语义 | 已验证事实 | 设计边界 |
|---|---|---|
| PDF 1.7/2.0 页、版本、修订 | EC3 阅读器 **SHALL** 接受列出的文件头，包括 1.7 和 2.0，偏移 **SHALL** 基于 `%PDF-` 的百分号。增量写入 **SHALL** 追加并保留原字节，新增 trailer **SHALL** 指向上一节，读取 **SHALL** 取对象的最新版本。Catalog `/Version` 可声明较晚版本（写入 **MAY**，从 1.4 起）。它缺失或早于文件头时，以文件头为准。页树、页面资源和内容流运算定义页面，坐标空间有自己的变换规则。［EC3 §7.5.2 54–55/69–70，§7.5.6 60/75，§7.7.2 表29 99/114，§7.7.3.3 104–107/119–122，§7.8.2 110/125，§8.3.2 节首 149/164］ | PDF 独占对象/xref/修订、页树和资源、内容流解释、裁剪/旋转/页面坐标。两种固定页面可以复用视口合成，PDF 按自身几何绘制。 |
| PDF 色彩 | 页级 `/OutputIntents` 是 2.0 的可选字段。输出意图可忽略；选择尊重时，有相应页级意图 **SHALL** 使用页级值。该 ICC 信息 **SHOULD** 补充源 ICCBased 或默认色彩空间；可用来转换至目标。BPC 的 `ON` 在适用转换中 **SHALL** 按 ISO 18619，`OFF` **SHALL NOT** 执行，缺省/`Default` 交给处理器，绝对色度意图 **SHALL** 视为 OFF。［EC3 §7.7.3.3 107/122，§14.11.5 820–824/835–839，§8.6.5.9 198/213］ | PDF 决定图形状态、源空间、意图与 BPC 的语义，色彩引擎执行转换。共享绘制层可携带色空间、资源与已解析的颜色转换计划。 |
| PDF 结构、批注与文字 | 逻辑结构与可见内容分开，对存在的逻辑结构 **SHALL** 采用层级并关联可见内容；未标记文件无该锚。文本标记批注 QuadPoints 为默认用户空间的四边形，顶点 **SHALL** 按逆时针次序。人类可读的 PDF text string 有 PDFDocEncoding、UTF‑16BE（前缀 **SHALL** 为 `FE FF`）、2.0 UTF‑8（前缀 **SHALL** 为 `EF BB BF`），处理 Unicode 的阅读器 **SHALL** 支持补充字符。大纲项 `/Title` 必需，`/Info /Title` 与批注 `/Contents` 适用文本字符串类型。［EC3 §14.7.1–2 722–723/737–738，§12.5.6.10 表182 492–493/507–508，§7.9.2.2 116–117/131–132，表151 445/460，§12.5.2 467/482，§14.3.3 716/731］ | 共享目录、标注和搜索服务的接口。PDF 保留原生目标、四边形、结构关联与原字节，页面文字另用 PDF 字体编码、ToUnicode 和替换文本路径。 |
| PDF 版本证据范围 | 2008/EC3 书签可对照文件头 47/69、增量更新 52/75、批注字典 390/482、逻辑结构 564/737、输出意图 641/835（均为各版文件页）；BPC §8.6.5.9 只有 EC3 对应书签。Catalog 页 79/112 与正文具体字段 EC3 文件页 114 是不同定位。［`pdf-section-crosswalk [SECTION: 7.5.2], [SECTION: 7.5.6], [SECTION: 7.7.2], [SECTION: 12.5.2], [SECTION: 14.7], [SECTION: 14.11.5], [SECTION: 8.6.5.9]`］ | 按版本建立能力矩阵。2008 版义务需对应正文证实。 |

**可共享的文字排版服务。** UAX #14 提供断行机会，选定实际断点要考虑可用尺寸与塑形后的字宽。声明 UAX14-C1 时须保留 §6.1 的断行和禁止位置并披露 §6.2 定制；C2 要披露高层覆盖并记录偏离 §6.1 的行为。CLReq 的行首行尾禁则和点号悬挂是地区和体例策略。OpenType `cmap` 映射默认字形，GSUB/GPOS/GDEF 提供替换、定位和布局信息，`fvar` 支持可变轴，`vmtx`/`VORG` 和竖排 feature 提供垂直度量、字形与起点。设计上，自研 EPUB 排版消费这些共享服务；WebView 通过一致性用例验证其等效行为；PDF 已定位的字形沿用页面坐标，字体外形解析可复用，塑形用于 UI/批注或生成新内容。［`uax14 #Scope, #UAX14-C1, #UAX14-C2, #BreakingRules, #TailorableBreakingRules`；`clreq #x6-1-1-prohibition-rules-for-line-start-and-line-end, #x6-1-3-hanging-punctuation-at-line-end`；`microsoft-typography` PDF 页 1146、1415、1555–1556、1570–1571、1600–1601、1667–1668、1970、1973、2126］

**方向解耦。** 设计分别持有 `SpineOrder`、全局 `PageProgression`（布局/槽位的方向规则）、每块计算后的 `WritingMode`、每 run 的 `TextOrientation`（字体、字符朝向、旋转），以及宿主 `Input → Next/Previous` 映射。CSS `direction` 与段内双向算法也保留各自作用域。PDF `/ViewerPreferences /Direction` 可给宿主跨页相对摆放提示，页码和页面内容保持原样。CLReq 描述页面从右向左配置、翻页动作从左向右；RTL 样例末页只写了移动方向，动作主体仍未确定。验收分别记录 spine 顺序、槽位置、行列轴、字形朝向、操作映射。［`knowledge/wiki/escalations.md`；`epub-33 #sec-css-prefixed-writing-modes-writing-mode, #sec-css-prefixed-writing-modes-text-orientation`；`clreq #id60`；EC3 §12.2 438/453；RTL 原始 `content_004.xhtml:7–8`］

### 高级能力的规范依据

| 主题 | 已验证的本地正文事实 | 对 Hebi 的约束 |
|---|---|---|
| EPUB 脚本环境 | 出版内容 **MAY** 包含脚本。阅读系统总体 **SHOULD** 支持脚本，包括指定条件下的流式容器内、FXL spine 级及滚动流式 spine 级。若支持流式 spine 级脚本，**MUST** 支持 `scrolled-doc`，**SHOULD** 支持 `scrolled-continuous`。其他场景 **MAY**。支持脚本时，出版物的 spine 级脚本 **MUST** 在同一用户特定出版物实例中共享唯一 origin；容器内脚本 **MUST NOT** 修改宿主及出版物其他内容 DOM 或容器尺寸。可限制网络和存储（**MAY**）。缺少脚本支持时，阅读系统 **MUST** 处理作者所提供的 fallback，规范允许作者用内在或 manifest fallback（**MAY**）。［`epub-33 #sec-scripted-support, #sec-scripted-context, #confreq-cd-scripted-container, #confreq-cd-scripted-spine, #confreq-cd-scripted-fallback`；`epub-rs-33 #sec-scripted-content, #confreq-rs-scripted-origin-shared, #confreq-rs-scripted-origin-user, #confreq-rs-scripted-container-dom, #confreq-rs-scripted-container-size, #confreq-rs-scripted-flow-scrolled, #confreq-rs-scripted-flbk, #confreq-rs-scripted-storage-block`］ | 发布版必须交付经过验收的脚本路径。按执行上下文分别声明能力，在受限端完整执行 fallback 规则。 |
| `epubReadingSystem` | 脚本支持条件下，阅读系统 **MUST** 扩展 navigator；所有加载的脚本内容文档及嵌套容器上下文 **MUST** 得到该对象，最迟在 `DOMContentLoaded`。附录 B 的 Window WebIDL 声明只读、SameObject；标准特征（dom-manipulation、layout-changes、touch-events、mouse-events、keyboard-events、spine-scripting）**MUST** 识别并返回布尔值，支持的标准无版本特征 **MUST** 忽略传入版本。DOM/layout 两特征仅用于 spine 级，容器内仍须执行隔离；附录未要求 WorkerNavigator，name/version/layoutStyle 已废弃。附录 B.4.1.1 描述未知特征为 undefined，而 WebIDL 声明返回 boolean，待对照互操作测试。［`epub-rs-33 #confreq-rs-scripted-readingsystem-object, #b-1-interface-definition, #scripting-req-readingsystem, #b-3-properties, #b-4-1-1-description, #scripting-req-readingsystem-features, #feature-dom-manipulation, #feature-layout-changes, #feature-spine-scripting`］ | 文档启动前注入受控对象。固定对象身份，标准项按当前执行上下文如实报告，未知值通过夹具确定。 |
| OCF 加密 | 有资源加密时创建者 **MUST** 提供 `META-INF/encryption.xml`。该文件、`mimetype`、`container.xml`、标准保留文件和包文档在禁止加密清单内，资源以整个成员加密；密文 ZIP 条目 **SHOULD** 存储。加密前压缩时创建者 **SHOULD** 提供 Compression/OriginalLength，未预压缩时 **MAY** 提供。［`epub-33 #sec-container-metainf-encryption.xml, #encryption-restrictions, #elemdef-enc-Compression, #confreq-zip-enc`］ | OCF 解析保护清单，授权层按资源交付内容；实现先识别正确算法，再处理 ZIP 层与加密内层各自的压缩。 |
| EPUB 字体混淆 | IDPF 方案从包唯一标识移除 XML 空白（U+0020、U+0009、U+000D、U+000A）、取得 UTF‑8 SHA‑1，以该值处理头部最多 1040 字节，创建者 **MUST** 在 ZIP 压缩前执行，并以 `http://www.idpf.org/2008/embedding`、字体 `CipherReference` 登记；阅读系统 **SHOULD** 支持去混淆。两份本地 `ocf-font_obfuscation` 夹具原始 XML 都用此 URI。Adobe 兼容变体的算法、URI 和有效夹具尚无本地权威证据。［`epub-33 #obfus-keygen, #obfus-key-unique-id, #obfus-algorithm, #obfus-specifying`；`epub-rs-33 #confreq-ocf-fobfus`；两个夹具 `META-INF/encryption.xml:3–8`］ | IDPF 字体解混淆与 DRM 分开，Adobe 为独立旧版处理器，待一手证据及向量齐备后启用。LCP 的合规条件另按对应规范及授权校验。 |
| PDF 加密/权限 | xref 流及字典字符串 **SHALL NOT** 加密或指定 Crypt filter。显式 `Crypt` **SHALL** 为 Filter 首项；访问前 **SHALL** 获授权。Standard Handler 区分 owner/user，`/P` 权限依 `/R`，阅读器 **SHALL** 执行权限。表 22 对辅助技术有独立 **SHOULD** 条件。PDF 2.0 禁用 R=5 旧专有扩展值，R=6 含 `Perms`（表 21）；旧算法按版本和合规配置处理。［EC3 §7.4.10 52–53/67–68，§7.5.8.2 66/81，§7.6.2 表20 71–74/86–89，§7.6.4.1–2、表21–22 76–79/91–94，§7.6.4.4.12 86/101，§7.6.5 节首 86/101，§7.6.6 90–94/105–109］ | 权限从源修订解析，经授权层统一执行。旧版 PDF 1.7 的节号须用 2008 书签独立定位（Standard Handler 文件页 66、Crypt filters 文件页 75），正文待补。 |
| PDF 签名 | 签名字节范围由 `ByteRange` 描述；追加保留原签名字节，DocMDP 对修改许可单独判断，验证 **SHALL** 先查摘要再核对许可；FieldMDP 保护指定字段。［EC3 §12.8.1 567–569/582–584，§12.8.2.2–4 573–577/588–592，表257 574/589］ | 将字节完整性、签名有效性、修订变化及写权限分开建模和展示。 |
| ICC 与透明度 | ICCBased 使用 ICC profile，N **SHALL** 匹配 profile 通道；PDF 2.0 阅读器 **SHALL** 支持 ICC.1:2010，来自对应 PDF 版本的受支持配置须正确使用。规范规定不支持更晚 ICC 版本时的 alternate 处理。透明组内和组进入父层的色彩变换须按绘制或 Do 时生效的渲染意图；BPC 与其他转换可能在最终输出之前发生。［EC3 §8.6.5.5 表65–67 191–193/206–208，§11.7.5.3 435–436/450–451，§8.6.5.9 198/213，§14.11.5 820–824/835–839］ | ICC v2/v4 和 BPC 是独立可测的纯 Rust 管线，规范容许的 alternate 记录降级来源。OCR 的模型、锚点和置信度是架构设计；PDF §9.10、§14.7 提供原生文本和结构语义。 |

<a id="evidence"></a>

## 3. 上游实现报告与统计口径

**已验证事实。** 指定的根 `reports/*.json` 实际有 18 份实现报告。另 18 份在 `epub33/reports/*.json`，同目录另有一个报告模板，排除后共 36 份。以 `knowledge/runs/expansion-01/epub-cases.json` 的 family 和精确 ID 联结。209 个条目排除 3 个模板，余 206 项（标为 3.3 的 186 项、3.4 的 20 项）。每格顺序为 **通过 / 失败 / 显式 n/a / 显式 null / 缺键**。样本单位是「报告 × 用例」，允许同一产品在两个快照重复。精确联结排除根目录 3 个、旧目录 56 个目录外报告结果，旧测试键保留为版本差异。［`epub-cases.json`、`epub-report-catalog.txt [REPORT: …]`、`knowledge/data_room/raw/epub/epub-tests/{reports,epub33/reports}/*.json`，上游提交 `3a702f311aab5b22f31fbe47aea2b845cb009f08`］

| family | 用例数 | reports 18 | epub33/reports 18 | 合计 36 |
|---|---:|---|---|---|
| CSS | 10 | 55/87/1/27/10 | 58/95/0/27/0 | 113/182/1/54/10 |
| Container | 16 | 166/47/12/40/23 | 172/59/6/40/11 | 338/106/18/80/34 |
| Content document | 11 | 122/26/7/10/33 | 84/29/3/10/72 | 206/55/10/20/105 |
| Layout | 58 | 263/138/48/89/506 | 256/96/10/119/563 | 519/234/58/208/1069 |
| Navigation | 9 | 90/12/3/12/45 | 75/6/6/13/62 | 165/18/9/25/107 |
| Package document | 31 | 232/137/35/112/42 | 231/129/43/143/12 | 463/266/78/255/54 |
| Publication | 24 | 195/82/15/88/52 | 189/71/21/97/54 | 384/153/36/185/106 |
| fxl | 6 | 1/1/4/0/102 | 41/25/6/30/6 | 42/26/10/30/108 |
| mol | 21 | 100/48/113/50/67 | 89/70/71/82/66 | 189/118/184/132/133 |
| pss | 2 | 8/13/3/10/2 | 6/18/2/10/0 | 14/31/5/20/2 |
| scr | 16 | 103/68/25/56/36 | 98/90/10/65/25 | 201/158/35/121/61 |
| sec | 2 | 4/12/2/0/18 | 4/12/0/0/20 | 8/24/2/0/38 |
| 全部 | 206 | 1339/671/268/494/936 | 1303/700/178/636/891 | 2642/1371/446/1130/1827 |

| 重点用例 | reports 18 | epub33/reports 18 | 合计 36 |
|---|---|---|---|
| pkg-spine-progression_rtl | 9/5/0/3/1 | 9/5/0/4/0 | 18/10/0/7/1 |
| css-epub-writing-mode | 12/2/0/3/1 | 14/1/0/3/0 | 26/3/0/6/1 |
| css-epub-text-orientation | 14/1/0/2/1 | 14/2/0/2/0 | 28/3/0/4/1 |
| lay-fxl-page-spread-right | 0/0/1/0/17 | 8/4/1/5/0 | 8/4/2/5/17 |
| cnt-css-fonts_ot | 16/1/1/0/0 | 0/0/0/0/18 | 16/1/1/0/18 |
| cnt-mathml-support | 13/2/1/1/1 | 14/3/0/1/0 | 27/5/1/2/1 |
| cnt-svg-css | 6/9/1/1/1 | 5/11/1/1/0 | 11/20/2/2/1 |

新版根目录中，改名后的 `lay-pp-page-spread-right` 为 7/4/2/4/1，原键缺失主要来自版本差异。旧目录报告的 `cnt-css-fonts` 为 12/4/0/2/0，无法单独推出 OTF 结果。36 份报告按用例所标版本切分为 3.3 的 2521/1294/438/1130/1313、3.4 的 121/77/8/0/514。报告覆盖与样本相关性制约跨后端的归因。［原始 `history/epub3.3_to_epub3.4_mapping.csv:49`、`history/test-version-mapping.json:926–943`］

从仓库根目录运行下列 Python 3 脚本可复现统计。

```python
from collections import Counter
from pathlib import Path
import json

def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))

root = Path("knowledge/data_room/raw/epub/epub-tests")
cases = {c["id"]: c for c in read(Path(
    "knowledge/runs/expansion-01/epub-cases.json"))["cases"] if not c["template"]}
cohorts = [[read(p)["tests"] for p in sorted((root / d).glob("*.json"))
            if "template" not in p.stem] for d in ("reports", "epub33/reports")]
states = (True, False, "n/a", None, "missing")
families = sorted({c["family"] for c in cases.values()})
groups = {family: [k for k, c in cases.items() if c["family"] == family]
          for family in families}
groups["Total"] = list(cases)
for version in ("3.3", "3.4"):
    groups[version] = [k for k, c in cases.items() if c["versions"] == [version]]
for fixture in (
    "pkg-spine-progression_rtl", "css-epub-writing-mode", "css-epub-text-orientation",
    "lay-fxl-page-spread-right", "cnt-css-fonts_ot", "cnt-mathml-support", "cnt-svg-css",
    "lay-pp-page-spread-right", "cnt-css-fonts",
):
    groups[fixture] = [fixture]
for label, cohort in zip(("reports", "epub33/reports", "total"),
                         (*cohorts, cohorts[0] + cohorts[1])):
    print(label, len(cohort))
    unmatched = sum(len(set(r) - cases.keys()) for r in cohort)
    print("unmatched", unmatched)
    for group, ids in groups.items():
        counts = Counter(r.get(k, "missing") for r in cohort for k in ids)
        print(group, *(counts[state] for state in states))
```

<a id="adr"></a>

## 4. 架构决策记录

### ADR-01 · EPUB 采用宿主排版并渐进扩大原生能力，PDF 使用纯 Rust 成像

**已验证。** 36 份报告中，CSS 族明确通过 113 项、失败 182 项。单项按明确判定计，前缀书写模式为 26/29、字符朝向 28/31、spine RTL 18/28、SVG CSS 11/31、Presentation MathML 27/32；根目录报告的 OTF 为 16/17。不同实现、平台和选测范围限制了引擎间归因。［第 3 节］

**设计。** M1 用宿主浏览器/WebView 承担 XHTML/CSS/SVG/MathML 排版，Rust 承担 OCF、脚本权限、出版物、资源、定位、FXL 槽、视图操作与能力分派。使用原生 Rust 全量自研 EPUB 排版会在 MVP 同时引入 CSS cascade、DOM 几何、字体、碎片化、SVG、MathML、脚本和无障碍风险。先交付受控子集的 `hebi-layout-native`，连接墨水屏、无 WebView 和无头路径。启用更广范围前，以同一 EPUB 夹具验证字形、几何、源锚、分页及资源预算。后端切换须可重新解析既有 locator。

**设计。** PDF 采用纯 Rust 文件/语义模型、按需对象解析、滤镜、解释器、字体解码、色彩与软件/GPU 栅格。M1 以软件路径作为确定性参考，GPU 可分阶段启用。纯 Rust 使 1.7/2.0 修订、语义、画面与色彩共用一个事实源，也把 JPX/JBIG2、Type3、复杂透明和 ICC 验证纳入交付成本。外部程序只用于独立夹具验证。后端工件须给出实际使用的过滤器、色彩和降级诊断。详见第 7.4 节。

### ADR-02 · 统一 Locator 外壳，保留版本化原生锚点

- **设计。** 一条 locator 属于某个产品分配的文档 ID 与具体修订，可附文本引用及上下文。书签用点，选区、高亮、搜索用范围；书中原生批注 ID、内容、外观、权限与用户 sidecar 注释分别保留，通过统一模型显示。公共 `resolve` 返回精确、唯一重定位、歧义或失效，并给出用于当前视图的几何和诊断。相同修订的原生 payload 可无损序列化；跨修订优先原锚，退回引用/上下文验证，歧义由调用方处理。命中结果随视图计算，持久记录只保存内容锚或 PDF 原生几何。
- **EPUB。** 保留原 CFI（含范围端点、断言或其他原始语法）及解析状态、rootfile/rendition、spine occurrence、资源 ID、DOM 路径、端点与偏向。WebView 和 canonical DOM 的映射显式处理文本拆分、适配层注入和宿主 DOM 偏移单位。序列化标记偏移单位，重排/改变字体/切换后端后重新 resolve；保存 CFI 和 range 的原始表示，独立生成用于检索的规范化文本并回指源区间。相同资源的不同 spine 出现各自保留标注。完整 CFI 文法和生成互操作列入补证。［`epub-33` Fragment identifiers；`epub-rs-33 #confreq-rs-pkg-duplicate-item-ui`］
- **PDF。** 保存 page object number/generation、修订、辅助页序、原始 `/Dest` 类型与参数或命名目标、原始默认用户空间四边形，另附结构元素对象、带页或表单流作用域的 MCID、ParentTree/对象引用和字形跨度。页面旋转、CropBox、UserUnit、DPR 仅进入正反变换。搜索先用可用的结构、ActualText 与 ToUnicode 映射，回退抽取注明置信度，扫描件显示无文本或使用用户启用的 OCR 锚。Unicode 解码在 PDF 字符串词法和解密之后按字段类型进行，保留原字节、编码、诊断和显示值，支持 BOM、PDFDocEncoding、补充字符、语言 escape 与双向控制符。对有效版本 1.7 中带 UTF‑8 BOM 的文本字段记录版本诊断；宽容模式可以显示，合规报告单列。错误编码可降级显示并保留原值。页面内容流字形码另走 CMap/ToUnicode。［EC3 §7.9.2.2 116–117/131–132，§9.10.2 节首 356/371，§14.7.1–2 722–723/737–738，§14.9.3–4 800/815］

### ADR-03 · 不可变随机读快照、修订与事务

- **共享读层。** `ByteSource` 只暴露长度、源快照标识、异步区间读和可选预取。文件/移动端内容 URI 可按宿主权限映射或读区间，HTTP Range 验证长度与 ETag；缺少稳定范围读取时可按预算将密文或非受保护内容转临时存储。异步操作携带取消信号，缓存、解码、并发、磁盘临时区各自有上限以及显式超限错误。快照失效时废弃旧请求和索引。［设计］
- **EPUB。** 只读 ZIP 尾部定位中央目录，按索引延迟读容器、OPF、nav、当前 spine、样式与资源。未压缩条目可直接切片；Deflate 成员按需解码、有限缓存，对非受保护成员的内部偏移可用受预算的临时解压支持。受保护成员只走授权内存或获准的加密缓存。OCF 校验路径、压缩方式、UTF‑8 名称、首项及资源范围；ZIP64 的偏移保留 64 位。回退链、重复资源、外链、字体混淆由 EPUB 模块处理。［设计；`epub-33 #sec-zip-container-zipreqs, #sec-zip-container-mime`］
- **PDF。** 独立保存 `SourceOffset` 与 `PdfOffset`，文件读边界用经检查的 `source = header_origin + pdf_offset`。由尾部有效 `startxref` 读 xref 表或流和 `/Prev` 链，支持对象流与混合 xref 时遵循对应优先级。按修订从新到旧挑选对象，free 项屏蔽旧对象；设置深度、循环和解码上限。有效版本取文件头与有效 Catalog 名称的较晚者。延迟加载页树分支、对象流、页面资源、图片和文本索引，格外大的页面按瓦片、有界解码和可观察降级处理。修复模式应隔离并标注结果。［设计；EC3 §7.5.2 54–55/69–70，§7.5.6 60/75，§7.7.2 表29 99/114，§7.5.7–8 节首 61/76、65/80］
- **增量写入。** M1 读取修订并将用户批注写入宿主管理的 sidecar。原生 PDF 写回列入 M2/M3，独立编辑事务先生成追加段和有效版本变更、验证基线修订和权限（含文档权限或签名策略），再由宿主锁或条件写入提交。在可恢复的宿主路径上 flush 并重开验证，新快照验证成功后发布给读取器。追加中断应保留原修订可读性；遇到无原子追加保证的存储使用临时产物或新文件。并发写入返回冲突，重试前重新基线化。［设计；EC3 §7.5.6 60/75］



### ADR-04 · 宿主边界和受限设备能力协商

核心库没有平台句柄、全局可变状态或隐式运行时。宿主拥有文件、凭据、调度、Web 进程、硬件表面、渲染提交、应用存储和权限交互。核心 `DocumentSnapshot` 对应源修订，`ViewSession` 携带 viewport、偏好、焦点、generation 与缓存预算。所有异步结果带文档修订和视图 generation，已过期结果在提交前丢弃。宿主能力由设备/版本测量确定，API 以 capability 和明确的降级原因表达。不同宿主共用可序列化 locator、标注和诊断。

| 宿主 | 适配设计 |
|---|---|
| Web | 无额外 WebView。WASM 核心读 File/Blob 或经校验的 Range；Web Worker 承载解析/渲染/OCR，单线程环境分块让步。浏览器 iframe 负责交互内容；Shadow DOM 只承载经惰性化、净化的静态呈现。专用隔离 origin 的受信 Service Worker 或该 origin 内创建的 Blob URL 按页面授权交付资源。主应用与出版物 origin 分离。WebGPU/Canvas 接收 tiles 或绘制数据。 |
| iOS | UniFFI 提供 Swift 调用、取消和错误 DTO；`WKWebView` 与 `WKURLSchemeHandler` 提供出版物资源桥，更严格的 origin 和外网阻断须实机验证。解析/解码在工作线程，WebKit 与图形提交在相应宿主队列。Metal 接 GPU 渲染结果，CGContext 接 CPU 像素；Vision OCR 是宿主实现。 |
| Desktop | Rust 直接调用或使用薄 C ABI，以不透明句柄、请求 ID、取消、事件泵及显式释放跨语言，panic 在 Rust 边界拦截。由宿主 WebView 与图形层合成。参考墨水屏运行路径使用纯 Rust 排版/栅格化和设备刷新策略。 |
| Android | 作为非首发扩展，沿用能力契约，未来以 UniFFI、宿主 WebView 与图形适配接入。 |

### ADR-05 · 授权、脚本与 OCR 是运行时能力

授权控制消费点和宿主输出。脚本受信桥与 OCR 插件经独立能力选择，按文档修订、授权域和视图生命周期管理。首发完整配置必须允许授权 EPUB 脚本执行，受限设备走可验证的容器隔离、静态 fallback 或带理由的降级。OCR 默认本地，可复用 PDF 渲染坐标；只有显式受许可才把内容交给跨进程服务，产品首发以端侧接口验收。OCR 与原生文本共同进入索引，原生精确锚优先。

### ADR-06 · 软打样与写回按独立能力验收

软打样请求指定工作流、设备 profile 与介质模拟参数，在纯 Rust CMS 中计算，与默认显示模式分离。原生写回要求内容授权与数字签名/修订约束分别允许所请求的变更。M1 sidecar 即为独立本地数据；PDF 未经源写回权限时，sidecar 所含用户数据和源内容引用仍按授权策略处理。

<a id="topology"></a>

## 5. 分层架构与 crate 拓扑

```mermaid
flowchart TD
  Host["Web / iOS / Desktop / 墨水屏宿主"] --> Bind["hebi-bindings-*"]
  Bind --> Reader["hebi-reader"]
  Reader --> EPUB["hebi-epub"]
  Reader --> PDF["hebi-pdf"]
  Reader --> Protection["hebi-protection"]
  EPUB --> IO["hebi-io"]
  PDF --> IO
  EPUB --> Protection
  PDF --> Protection
  PDF --> CMS["hebi-color"]
  PDF --> Text["hebi-text"]
  Host --> Adapt["浏览器 / WebView / 原生排版 / OCR 适配"]
  Adapt --> EPUB
  Adapt --> Text
  Host --> Render["hebi-render-cpu / hebi-render-gpu"]
  Render --> CMS
  IO --> API["hebi-api"]
  Protection --> API
  CMS --> API
  Text --> API
  Reader --> API
```

| crate | 所有权 | 允许直接依赖的核心 crate |
|---|---|---|
| `hebi-api` | 原生锚 DTO、坐标、权限、异步、DisplayList、buffer/refresh 与错误类型。 | — |
| `hebi-io` | 有界 ReadAt、源 revision、range、缓存计量。 | api |
| `hebi-protection` | 授权、租约、密钥和机密内容生命周期，`DrmProvider` 边界。 | api |
| `hebi-epub` | OCF/ZIP、OPF、资源清单、DOM 身份、spine、FXL、脚本判别和 Creator fallback；`EpubLayout` 契约。 | api、io、protection |
| `hebi-pdf` | 纯 Rust `syntax/xref/revisions/filters/security/page/functions/imaging/fonts/structure/write`。含 Standard/Public-key security handler 契约和 PDF 原生编辑。 | api、io、protection、text、color |
| `hebi-text` | OpenType、字形与塑形、UAX #14、语言策略及 CLReq 定制。 | api |
| `hebi-color` | ICC/CMS、颜色空间、BPC、软打样计划、调色板量化前输出。 | api |
| `hebi-render-cpu` / `hebi-render-gpu` | 软件像素路径与 GPU 加速，图像、矢量、组、瓦片、呈现能力。 | api、color |
| `hebi-layout-browser` / `hebi-layout-webview` | 浏览器 iframe/受控资源桥，或平台 WebView 桥、DOM 检索与布局结果。 | api、epub |
| `hebi-layout-native` | Rust 排版与可测子集，供墨水屏、Web WASM 和无头宿主装配。 | api、epub、text |
| `hebi-drm-*` / `hebi-ocr-*` | LCP/自定义授权实现、端侧 OCR / iOS Vision / Worker / 桌面等插件。 | api；DRM 可依赖 protection |
| `hebi-reader` | Document/View 会话、能力协商、标注、索引、任务编排，注入后端。 | api、epub、pdf、io、protection |
| `hebi-bindings-web` / `hebi-bindings-uniffi` / `hebi-bindings-c` | WASM、Swift/后续 Kotlin、C ABI 的所有权、线程和 DTO 映射，宿主装配入口。 | api、reader、具体适配实现 |

箭头为依赖方向。格式 crate 不相互引用，`hebi-api` DTO 不指向解析器内部对象。适配器依赖契约；运行时通过注入把请求交给实现。M0 可将单一职责先作为内部模块，最终拆分应维持上述依赖方向。纯 Rust PDF 路径的构建验证必须覆盖 WASM 与 native，禁止将 C/C++ PDF 解码、CMS 或渲染包装成降级实现。

<a id="contracts"></a>

## 6. 核心 Rust Trait 与 IR 契约

以下签名为契约草案，示例省略了 DTO 的字段定义。ABI 不传递 Rust 对象布局；公开句柄、版本化 DTO 或类型受限的缓冲代替。未来可能变化的上下文信息用类型化能力声明扩展，原生 Locator payload 的旧版本须能解码。

```rust
use std::{future::Future, pin::Pin};

type Job<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + 'a>>;

trait ByteSource {
    fn snapshot(&self) -> SourceSnapshot;
    fn read_at(&self, range: SourceRange, ctx: RequestCtx) -> Job<'_, Bytes>;
}

enum Anchor {
    Epub(EpubAnchor),
    Pdf(PdfAnchor),
}

struct Locator {
    document: DocumentId,
    revision: RevisionId,
    anchor: Anchor,
    quote: Option<TextQuote>,
}

trait Document {
    fn metadata(&self, ctx: RequestCtx) -> Job<'_, Metadata>;
    fn outline(&self, ctx: RequestCtx) -> Job<'_, Vec<OutlineEntry>>;
    fn resolve(&self, at: Locator, view: ViewKey, ctx: RequestCtx)
        -> Job<'_, ResolvedAnchor>;
    fn search(&self, query: SearchQuery, ctx: RequestCtx) -> Job<'_, SearchPage>;
    fn annotations(&self, scope: AnnotationScope, ctx: RequestCtx)
        -> Job<'_, AnnotationPage>;
}

trait EpubLayout {
    fn capabilities(&self) -> LayoutCapabilities;
    fn layout(&self, content: AuthorizedSpine, spec: LayoutSpec, ctx: RequestCtx)
        -> Job<'_, LayoutFrame>;
}

trait PdfImaging {
    fn scene(&self, page: AuthorizedPdfPage, spec: SceneSpec, ctx: RequestCtx)
        -> Job<'_, DisplayList>;
}

trait Rasterizer {
    fn render(&self, scene: DisplayList, spec: RasterSpec, ctx: RequestCtx)
        -> Job<'_, FrameUpdate>;
}

trait DrmProvider {
    fn authorize(&self, request: LicenseRequest, ctx: RequestCtx)
        -> Job<'_, AccessLease>;
    fn open_resource(&self, lease: &AccessLease, source: CipherResource, ctx: RequestCtx)
        -> Job<'_, RestrictedBytes>;
}

trait PdfSecurityHandler {
    fn authenticate(&self, envelope: PdfEncryption, credential: SecretInput, ctx: RequestCtx)
        -> Job<'_, AccessLease>;
    fn open_object(&self, lease: &AccessLease, object: CipherObject, ctx: RequestCtx)
        -> Job<'_, RestrictedBytes>;
}

trait OcrProvider {
    fn capabilities(&self) -> OcrCapabilities;
    fn recognize(&self, input: OcrInput, ctx: RequestCtx) -> Job<'_, OcrResult>;
}

enum RenderPayload {
    DisplayList(DisplayList),
    Tiles(TileBatch),
    HostSurface(SurfaceToken),
}

struct FrameUpdate {
    revision: RevisionId,
    generation: ViewGeneration,
    payload: RenderPayload,
    dirty: DirtyRects,
    refresh: RefreshHint,
}

enum RefreshHint {
    NoUpdate,
    Partial,
    Full(FullRefreshReason),
}

enum PixelFormat {
    Rgba8Premul,
    Rgba16Float,
    Gray8,
    Mono1Dithered,
}
```

- **I/O 与授权。** `SourceRange` 使用 64 位位置、调用预算内长度，区间读取要求精确成功或返回类型化错误。授权返回短生命周期的 opaque lease，密钥和受保护字节仅在所属信任域有效。`RequestCtx` 带租约、取消、预算和视图代次；授权对象只能由解析/保护层构造。
- **定位与索引。** `EpubAnchor` 保存 rendition、occurrence、资源、原始 CFI 与带明确偏移单位的端点。`PdfAnchor` 保存页 Ref/generation、默认用户空间点或 quads、原生 Dest 参数和可选的结构及 OCR 锚。图形坐标保留变换，用户持久数据存内容坐标。提供 `hit_test`、`rects_for`、`navigate(Next/Previous)`。搜索结果带页游标、来源、置信度及 locator。
- **绘制 IR。** `DisplayList` 是保序的路径、字形、图像、clip、变换、组、混合、mask、Shading/Pattern 与色彩引用。图像保留源 profile、样本编码与解码策略，字形保留实例、glyph ID、advance、cluster 与源 provenance。PDF 的 Shading/Pattern、透明组等由 typed IR 表达，软件路径为规定的参考执行器。浏览器/WebView 可交付 `HostSurface` 或经认证的快照，`HostSurface` 是会话 token，不包含平台原始指针。
- **缓冲和并发。** Tile buffer 带宽、高、stride、格式、色彩描述、alpha、tile 变换、行方向、所有权与可选同步 fence。CPU 缓冲保持到宿主 release，跨进程传输经特性协商，本地线程限制由适配器记录。`Job` 支持单线程平台，跨线程传递 `Send` DTO 与结果事件。用户可见画面只能提交当前 generation，刷新计数仅记录设备确认的更新。

<a id="designs"></a>

## 7. 专项设计

### 7.1 墨水屏渲染契约

**设计。** 宿主上报分辨率、旋转、刷新矩形对齐、支持的波形、灰阶、帧率和内存预算。墨水屏 `ViewSession` 只提交离散页，禁平滑滚动和翻页动画。流式 EPUB 随 viewport 与字体配置重新分页，FXL 与 PDF 使用原页面几何缩放或分窗离散阅读。逻辑 Next/Previous 和物理手势按第 2 节解耦。

- `RasterSpec` 包含像素格式、目标曲线和抖动策略。在完成颜色管理、透明合成和介质模拟后，映射到 `Gray8` 或 `Mono1Dithered`。1-bit 按设备画布坐标稳定抖动，声明 bit 顺序、stride 和极性。拼接局刷后的像素应与同页全刷一致。
- `DirtyRects` 以设备像素半开区间表示。根据上一设备确认的 generation 比较并对齐、合并区域。局部高亮、选区及脚本变化使用局刷；首帧、跨页、旋转、缩放、色彩切换或面积、矩形数、残影预算超限提示全刷。无变化输出 `NoUpdate`。宿主按波形、温度、面板忙碌和反馈最终选择；局刷余量只按已确认更新消耗。
- 可见瓦片优先，预取下一页的小量元数据和可回收资源。翻页取消旧 generation，合并高频布局/脚本 invalidation，OCR 和预取共同遵守前台 CPU 和像素预算。
- 无 WebView 或受限 WebView 时协商 `hebi-layout-native`，先实现横竖排、离散分页、嵌入字体和基本 FXL。遇到暂未支持的复杂 CSS/SVG/MathML 或脚本，使用授权宿主的快照（可用时）或出版物 fallback，明确返回缺失能力。WebView 的局刷需要像素和刷新矩形的可靠采集；无法验证时提交全刷。PDF 保留纯 Rust 软件路径。

### 7.2 DRM、安全边界和增量写回

**设计。** `ByteSource → 文件引导元数据 → Protection / Grant → 授权的资源或对象源 → 解析器和输出`。OCF 中央目录/OPF 与 PDF trailer/xref/Encrypt 先以公开、限量模式解析，再由保护层颁发短期 `AccessLease`。错误区分 `Locked`、`Denied`、`Expired`、`UnsupportedScheme` 和 `Corrupt`。锁定时保留许可的用户数据，通过宿主发起解锁。

| 边界 | 设计约束 |
|---|---|
| EPUB | 解析 `encryption.xml` 并归一化资源 URI。外层 ZIP 解包 → provider 验证授权及解密 → 按 Compression 元数据处理加密前压缩并校验 OriginalLength。IDPF 字体去混淆走独立预处理，Adobe 是独立兼容能力。LCP provider 接入许可签名/状态、凭据与授权区域，续期只由获授权的宿主发起。自定义 DRM 接同一租约和输出契约。 |
| PDF | Standard Handler 纯 Rust 按 `V/R/CF` 判权和解密，含适用旧版 RC4/AES 与 R6 权限校验。Public-key handler 利用宿主密钥引用完成认证，PDF 内容算法留在 Rust。分派 `StrF/StmF/EFF`、显式首项 `Crypt`、`Identity` 和 `EncryptMetadata`；加密对象流解一次，流内字符串采用该上下文。xref、trailer ID、Encrypt 字节和签名 Contents 按 EC3 对应例外处理。旧专有 R5 仅进入待验证兼容配置。 |
| 权限 | 按认证身份、有效版本和 `/P` 位生成权限，再与许可证和宿主约束求交。分别检查 Render、Copy/Extract、AssistiveAccess、Search、OCR、Print、Edit/Annotate 与 Export/Capture。搜索、OCR、摘要、剪贴板、sidecar 引用和 FFI 结果按同样策略；只允许检索时，可只在授权域返回位置。用户输入的批注独立保留，源内容引用受提取权限裁剪。 |
| 密钥与持久化 | 密钥及受保护字节仅在授权域流转，限制复制、调试输出和寿命。释放、取消、认证失败或撤权时清零可控内存。跨平台的 JS、系统图形和 OCR 边界只交付最小必须数据，不能证明清零或存储隔离时明确限制支持范围。禁止受保护内容明文写入磁盘、临时目录、崩溃转储/日志、索引与 Service Worker CacheStorage；授权缓存持久化需以宿主密钥加密，隔离用户、文档修订和授权域。Web 资源使用 no-store、短租约及 URL 回收。 |
| 不受信任内容 | 容器路径保持在包根，XML 禁外部实体和 DTD。对象数、递归、尾部扫描、图像、字体、ICC、压缩膨胀和执行配额独立限量。PDF Actions/附件仅经许可的宿主 UI，PDF JavaScript 与 EPUB 已批准的脚本路径隔离。 |

**M1 sidecar。** 保存用户输入、定位、修订和同步版本。写副本和修改源分别判权。保留原始坐标、锚点和未修改内容的处理状态。

**M2–M3 原生写回。** `plan_append` 确认待变更对象、基线 xref/源 hash 或 ETag、授权及源加密要求，构造有界追加段，保留原始字节并连接 `/Prev`，需要时用追加 Catalog 升级 `/Version`。先验证原 ByteRange 摘要与信任状态，再按 DocMDP/FieldMDP 检查所有相关修订差异。保存签名原字节和保留对新修订的认可分别判断。签名/权限无法确认或会造成未授权改动时保留 sidecar。宿主用写锁或条件写再次核对基线；不可原子持久化的介质使用新文件或等价事务。取消、崩溃和部分写入后可恢复上个合法修订。提交后重开验证预期批注、xref 链、原前缀与签名状态，再发布新快照。

### 7.3 EPUB 脚本沙箱与异步 OCR

**脚本设计。** 内容视为不受信任。根据 manifest、类型和实际执行上下文分派 FXL spine、流式 scrolled-doc/scrolled-continuous spine、受限容器及 fallback。启动时注入同一受控 `navigator.epubReadingSystem` 实例；DOM 修改仅限已获准的 spine 文档。在容器级使用独立受限 iframe，限制父及其它书内 DOM 访问，外层固定容器尺寸。脚本不得屏蔽读者界面兜底导航；旧 generation 的消息、布局和渲染失效。

- **Web。** 同一用户特定出版物实例复用唯一 origin，脚本宿主用该 origin 的 sandbox iframe，主应用在独立 origin。嵌套受限容器使用更严格的独立 sandbox。Shadow DOM 只进入无可执行内容的静态路径。可信 Service Worker 按会话和资源授权交付包内请求；无法使用时，在已隔离 origin 内创建并回收 Blob URL。Bridge 校验 source、会话 scope、消息类型和大小；内容无权注册自身 SW、取宿主密钥或放宽网络策略。
- **iOS / Desktop。** 独立非持久 WebView，`WKURLSchemeHandler` 或桌面等效宿主资源映射，按真实 origin 和 UI 线程规则注入。scheme 安全属性由实机证实。WKWebView/桌面 WebView 的导航/请求控制与 CSP、sandbox、会话存储策略共同实施。
- **网络与生命周期。** CSP 默认拒绝，只开放会话授权的出版物资源，禁联网 API、外部表单、弹窗、下载及未授权持久存储。必须通过真实请求跟踪确认子框架自导航、重定向和元素请求无法触及外网；仅 CSP/SW 的配置不足以证明。冻结、离开文档、授权改变或过载时取消请求、终止会话、撤销资源 URL 与桥 token。宿主隔离原型未达标时报告明确安全降级，启用作者 fallback，未达标路径不计为脚本通过。
- **原生与墨水屏。** 原生 Rust 排版首版静态处理 fallback。具备受控脚本宿主的设备可运行已验收的 FXL/容器脚本，将 invalidation 归并为离散刷新。受限设备只呈现安全的静态内容；作者无 fallback 时明确说明并允许返回目录。完整首发宿主依第 8 节验收脚本能力。

**OCR 设计。** `OcrInput` 持有已授权 PDF 页面裁剪图、像素到 PDF 默认用户空间的逆矩阵、语言、DPI、源修订、模型版本和预算。`OcrResult` 回传带来源、置信度、阅读顺序和逐词/cluster 几何的结果。端侧模型、iOS Vision、Web Worker、桌面实现使用同一异步 Trait。前台页可取消优先，后台/OCR 不抢占翻页的 CPU 与像素配额。

1. 可验证的原生 ToUnicode 与结构树/ActualText 为优先来源；只有缺文本、低置信或扫描区域触发 OCR。对重叠的隐藏文本与 OCR 做区域和文本去重，优先保留可靠原生锚；无法映射的锚保留 OCR provenance、文本范围及置信度。
2. 将 crop、旋转、UserUnit、DPR、tile offset 反变换到默认用户空间 quads。点击、搜索和高亮通过相同几何解析，检索规范化保留原始 OCR 区间。重识别或源修订变化时按区域与引用验证匹配，歧义显式返回。
3. 缓存键包含授权域、源 revision、页 Ref、区域、DPI、语言、模型版本与源像素标识。输出遵守抽取权限，图像 Buffer 和缓存随撤权/失效回收。在宿主许可之外禁止跨进程或外部传输。

### 7.4 纯 Rust PDF 与印刷级软打样

| 阶段 | 实现与验证 |
|---|---|
| 引导和修订 | 头 `%PDF-` 定义读偏移基准。从尾 `startxref` 读取 xref 表或流，合并混合 xref，追踪 `/Prev`，按需解码压缩对象流。新修订优先，free 项屏蔽旧对象；计算有效 `/Version`。使用循环、深度、对象数以及膨胀预算，修复模式单独报告。［EC3 §7.5.2 54–55/69–70，§7.5.6–8 60–69/75–84，含 §7.5.8.2 66/81］ |
| 压缩与加密过滤器 | 按 `/Filter`、`/DecodeParms` 和授权上下文构造有界过滤链，覆盖 ASCIIHex、ASCII85、RunLength、LZW/Flate Predictor、DCT、JPX、JBIG2、CCITT、Crypt。DCT/JPX 保留原位深、色彩与透明信息；JBIG2 限制全局 segment，CCITT 验证行宽与模式。夹具覆盖正常、组合、越界、截断和预算。［EC3 §7.4 34–53/49–68；子节定位见 `pdf-section-crosswalk [SECTION: 7.4.1]`–`[SECTION: 7.4.10]`］ |
| 解释器与图形状态 | 解释有序操作数和运算符，保存 q/Q、CTM、路径、描边/填充/裁剪、文本矩阵、资源和颜色转换状态。绘制有序页内容流、Form/图像 XObject、批注外观，保留跨流和调用边界的有效状态。［EC3 §7.8.2 110/125，§8.3.2 节首 149/164，§9.4 节首 306/321］ |
| 字体和文本 | 支持 Type1、CFF/Type1C/CID CFF、TrueType、Type3、Type0/CID、编码与 CMap。绘制路径按 PDF 字形选择、宽度和位移执行；Type3 在受控图形状态解释 CharProcs。抽取路径使用 ToUnicode、实际文本和结构关联。PDF Text String BOM 另行解码。字体替换产生可观测诊断。［EC3 §9.6、§9.7 节首 313/328、327/342；§9.9、§9.10 节首 351/366、355/370；§7.9.2.2 116–117/131–132］ |
| 复杂成像 | 处理隔离和镂空透明组、混合空间、混合模式、alpha/luminosity 软蒙版、颜色叠印、函数 Shading、着色及未着色 Pattern。分瓦片保留组语义及边缘所需的重叠。［EC3 §8.7、§11.4、§11.6、§11.7.4 节首 219/234、402/417、415/430、428/443；书签范围内的各操作须逐项依据正文验证］ |
| 栅格化 | 同一 DisplayList 交由纯 Rust CPU 矢量+图像栅格或 GPU 实现。CPU 为确定性参考，GPU 可对复杂操作调用相同 Rust CPU 函数合成中间瓦片；报告精度和降级。宿主不得重复执行已应用的转换。 |

**颜色计划。** 保留对象源、混合空间、印刷目标、宿主设备 profile 及每次转换参数。启用尊重输出意图时，页级意图优先于适用文档级意图；工作流选择匹配的 subtype 和配置。默认屏显可以独立于输出意图，但始终尊重源 ICCBased 与默认色空间。软打样请求指定印刷目标、设备 ICC 和介质模拟，profile 解析失败或缺失须显式输出失败/降级。

- **ICC v2/v4。** 纯 Rust CMS 校验 header、tag、位深、曲线和 CLUT 形状，执行适用的矩阵/TRC、A2B/B2A、LUT 和 PCS XYZ/Lab 转换。DeviceGray/RGB/CMYK 有明确默认配置，支持 CalGray、CalRGB、Lab、ICCBased、Indexed，Separation/DeviceN 保留着色剂、tint transform、alternate 和 overprint。透明组先按规范在组混合空间合成，再按相应意图转入父组；目标不支持的专色和 alternate 近似须标记。［EC3 §8.6.5.3–6 节首 187/202、189/204、191/206、194/209；§8.6.6.4–5 节首 200/215、203/218］
- **ISO 18619 BPC。** 图形状态带 `UseBlackPtComp`，将 ON、OFF、Default 和绝对色度强制 OFF 传到执行转换的阶段。缓存键至少含源/混合/目标 profile 指纹、渲染意图、实际 BPC、介质模拟和输出格式。测试覆盖对象到组、组到父组及最终输出。ISO 18619 算法原文和参考向量另行补齐。［EC3 §8.6.5.9 198/213，§11.7.5.3 435–436/450–451］
- **输出转换。** Web 以 sRGB 为兼容目标，经过能力验证时协商 Display-P3。软打样由印刷目标及纸白/墨黑模拟转换到当前设备，明确能否复现色域。墨水屏在软打样或默认屏显之后应用校准灰阶、Gray8 或稳定灰阶抖动，留存颜色 trace 供有彩色目标的独立校验。屏幕和面板模拟不能用于证明实体印刷质量。
- **验收。** 锁定参考 ICC、源样本、BPC、介质模拟、像素格式和设备目标，验证页级优先、组内转换、专色、透明度与 CPU/GPU 等价。参考实现只用于开发阶段交叉校验。［EC3 §14.11.5 820–824/835–839；第 9.1 节两个颜色样例］

<a id="milestones"></a>

## 8. M0–M3 与验收预算

以下均为**设计验收门槛**。Hebi 尚无出版物兼容性或性能测量。每次验收记录构建、平台与后端版本、用例与语料提交、权限/输入模式、viewport、DPR、字体、色彩配置和结果。失败、未执行、适用条件和规范强度分别记录。

| 阶段 | 交付边界 | 可量化退出条件 |
|---|---|---|
| M0 · 原型与契约 | `ByteSource`、预算、授权/脚本/OCR Trait；ZIP 中央目录及 xref 表/流、对象流、修订图；CPU 最小绘制 reference、灰阶帧结构。 | 7/7 EPUB 确认 OPF、nav、spine 和 manifest；7/7 PDF 确认头、startxref、页数、有效版本。原始 locator 序列化往返 100%；两格式对区间越界、取消、过期 revision 分别有正反例。每个首发宿主提交资源桥、CPU 输出、ABI 内存所有权测试；墨水屏原型展示一帧全刷及一帧局刷。 |
| M1 · 首发可阅读 MVP | Web 浏览器、iOS/Desktop WebView；原生 EPUB 受限排版与离散页；纯 Rust PDF xref、Flate/ASCII85、基本资源与路径、Type1/TrueType、文本和外观；sidecar；脚本/OCR/DRM 的可运行初版。 | 每个首发宿主通过 4/4 EPUB（RTL 顺序/槽位、两种前缀 CSS、OTF）和 5/5 PDF（Simple、offset、incremental、两份 UTF‑8）。每格式 20 个锚跨重排或 PDF 缩放/旋转保持定位。至少 1 套无 WebView 墨水屏参考配置，验证离散翻页、Gray8、稳定 1-bit、高亮脏区。授权脚本最小集验证 FXL spine 和流式容器内、`scrolled-doc`（若启用流式 spine）；端侧 OCR 至少验证一页扫描及一页原生/扫描混合；DRM 初版验证 PDF Standard 用户/Owner 和权限拒绝、EPUB IDPF；发布声明须列出尚在 M2–M3 的能力。 |
| M2 · 格式能力与写回 | EPUB 继续扩大原生 CSS、FXL、SVG/MathML；纯 Rust PDF 完成全部列出的过滤器分派和适用类型、字体/CMap、复合透明及 CMS 主要路径；DRM LCP/自定义 Provider、PDF 扩展安全处理；OCR 去重/几何；受控原生增量回写。 | 配置宣称完整支持的路径须满足关键 7/7 EPUB、7/7 PDF 中的对应条件，两个颜色样例均有匹配的选择/转换 trace 和参考渲染。每类 PDF 过滤器至少 2 个有效正例及 1 个错误/预算例。M2 先对无签名允许批注的样本做 100% 写回、重开、原前缀哈希对照和并发冲突；签名策略未通过的样本仍保留 sidecar。LCP 和自定义 provider 各通过一条授权和拒绝/撤销路径。 |
| M3 · 高兼容性与安全验收 | 完成纯 Rust PDF 1.7/2.0 的复杂字体、混合、过滤器、ICC v2/v4、ISO 18619 与签名回写验收。发布路径具备 EPUB 脚本、DRM、OCR、软打样。墨水屏按实际能力报告受限的脚本和色彩输出。 | 经核对且适用的 MUST/SHALL 冻结测试全部执行并通过；SHOULD 通过率 ≥95%，冻结 EPUB 适用清单执行覆盖 ≥90%，未执行逐项登记。各个声明支持的完整宿主保持 7/7+7/7 基线。三首发宿主逐个验证授权脚本的 origin、容器约束、navigator 对象、fallback 以及外网/持久化阻断；DRM 解密、权限、过期和无明文持久化复测。PDF 每个已承诺能力×版本至少 2 个正例和 1 个异常/降级例；签名样本覆盖原始签名验证、DocMDP 允许或拒绝、FieldMDP 保护、基线冲突及中断恢复；失败用例不得留下新可见修订。 |

| 暂定预算 | 验收配置 |
|---|---|
| 通用 | 固定语料中至少各一份 ≥500 MiB PDF/EPUB，参考设备至少 20 次冷启动，首屏 p95 ≤2 s。除已登记的超大首屏资源/索引，首屏读取量 ≤5%。三屏跳转后核心常驻缓存+在途解码峰值 ≤128 MiB，WebView/GPU 宿主内存另记。 |
| 墨水屏 | 参考设备固定分辨率、波形、电源条件和固件，至少 50 次稳定翻页与 50 次局部更新。面板提交前 CPU 活跃时间 p95 ≤200 ms/翻页、≤50 ms/高亮局刷；面板显示耗时单测。常驻核心缓存+在途解码峰值 ≤48 MiB，像素缓冲 ≤12 MiB，可见任务优先且同时最多一个 CPU 密集解码任务。 |
| 刷新 | 静态页 50 次局部高亮中，在区域与残影预算允许的前提下 ≥95% 输出局刷，设备坐标中脏矩形之外 0 非预期像素变化，全刷与局刷后的软件像素一致。无变化更新 100% 省略。不同面板的波形、全刷频率和残影阈值按实测配置。 |
| OCR 与色彩 | 冻结端侧语料的文字及区域基线，再设分语言词准确率目标；所有几何用例跨方向重投影误差 ≤1 设备像素。软打样参考测试的色块先用 ΔE00 p95 ≤2 做工程门槛，同时核对 profile、BPC、绝对色度及组转换 trace，阈值以选定参考数据定稿。 |

写回与脚本安全关键路径以门槛为准，首个失败样本进入诊断和重测；上游阅读系统的报告只参与论证和回归选样。

<a id="fixtures"></a>

## 9. 14 个本地样例走查

### 9.1 PDF 2.0 · 纯 Rust 文件与成像路径

下列数字与对象来自原始 7 文件，经只读 Python 字节检查和 qpdf 对象读取；画面旁证来自既有 Poppler 记录。每项走查是纯 Rust Hebi 的验收设计。直接检查对象解析、Rust 图形解释器和软件/GPU 输出，qpdf 与 Poppler 只提供独立旁证。样例提交 `c20f2c17bfcc4baab7cfe62e70fae64caf14d5fa`。［`pdf20examples-catalog [EXAMPLE: 文件名]`；原始目录 `knowledge/data_room/raw/pdf/pdf20examples/`；`pdf-poppler-observations [RENDER: …]`］

1. **Simple PDF 2.0 file.pdf。** 原始 xref 在 4851，页 `4 0 R` 按序引用 `5 0 R`、`6 0 R`，带 Type1 `F1`；Catalog 有 XMP。走查时，解析页树和两个连续内容流，构造路径、线型、文本状态和字形，搜索 `HelloWorld` 返回页引用与几何，重画时显示形状、虚线和该文字。流顺序或图形/文字状态处理错误、路径/字串缺失、放大后锚移位即失败。
2. **PDF 2.0 with offset start.pdf。** `%PDF-` 从 656 开始，`startxref=4248` 指向容器字节 4904 的 xref；页 `4 0 R` 的 `6 0 R` 包含 `This is a PDF 2.0 document`。走查时，源偏移在 I/O 入口加一次 origin，解析、搜索及渲染同一页。若 trace 落到 4248、靠全盘扫描才打开、或相同对象被重复加偏移，即失败。
3. **PDF 2.0 via incremental save.pdf。** 文件头 1.7，两个 xref 4287、5342，新增 trailer `/Prev 4287`，最新版 Catalog `1 0 R /Version /2.0`；同号 `6 0 R` 的最新流写着 `PDF 2.0 Words Have Spacing`，与 README 预期措辞有出入。走查时，新到旧合并而保留修订来源，页 `4 0 R` 的文本和定位使用最新流，展示 2.0；并验证旧修订仍可按裁定的快照查看。只认 1.7、搜索命中旧流或画面/索引修订不同即失败。
4. **PDF 2.0 UTF-8 string and annotation.pdf。** 页 `5 0 R` 引用高亮 `2 0 R`，`/Contents` 为 EF BB BF + 泰文，`/QuadPoints` 对应 `/Rect [100 200 400 236]`，`/AP /N` 指向画黄色矩形的 Form `3 0 R`。走查时，解析原生注释与原始坐标，画 AP、UI 单独展示注释文本，检查变换后区域仍可点击。出现泰文乱码、改写原生顶点顺序、点击区域偏移或未用外观流即失败。［另见 EC3 §12.5.2 表166、§12.5.5 节首 474/489、§12.5.6.10 表182 492–493/507–508］
5. **pdf20-utf8-test.pdf。** `/Info 2`、大纲 `8 → 9/10/11`（目标指向页 `12 0 R /XYZ`）、`/StructTreeRoot 7`、`/ParentTree 14`、结构元素 `24` 的 `/ActualText`、`/Alt`。原始十六进制及字面字符串八进制转义 `\357\273\277` 解码后，确认 `2 /Title`、三个大纲 `/Title`、`24 /ActualText` 和 `24 /Alt` 的 BOM 都是 EF BB BF，补齐归档中 `9` 和 `24` 的缺项；对象 3、4 的 `/Name` 也经原字节确认是 EF BB BF。走查时，文档标题保留非 BMP 字符，大纲标签保留变体序列和 bidi 控制符；目录跳到三组不同 XYZ；结构路径连到页 12 的图形语义，查询和可访问呈现区分 ActualText/Alt。若 BOM 混入 UI、字符丢失、三项坐标被合成同一项，或结构锚断开，即失败。另造 FE FF/PDFDocEncoding 和异常字符串列入验证。［`pdf20examples-utf8.txt`；EC3 §14.9.3–4 800/815］
6. **PDF 2.0 image with BPC.pdf。** 页 `3` 的图形状态 `4` 为 `/UseBlackPtComp /ON`、`/RI /Perceptual`。图像 `6/7` 的 JPEG 压缩流逐字节相同，分别取 `5 /CalRGB` 与 `/DeviceRGB`，流 `8` 用两套矩阵放置。走查时，两个对象各保留自己的源空间和几何，目标 ICC 固定时分别记录适用的 BPC 与变换，参考图验证颜色差。相同 JPEG 使引擎误合并两种颜色语义、BPC trace 丢失，或绝对色度对照仍启用 BPC，即失败。两图颜色不同本身不足以隔离 BPC，须对单一源空间做 ON/OFF 对照。
7. **PDF 2.0 with page level output intent.pdf。** 页 1 为 `3 0 R`，页 2 为 `4 0 R`，共享内容 `6` 与图像 `5`；页一级的 ICC `10` 为 eciRGB，Catalog ICC `9` 为 Adobe RGB (1998)，是不同字节的 ICC 流。走查时，按页对象定位或链接，两页仍可共享源解码；尊重该 PDF/X 意图时，页 1 选 `10`、页 2 用 Catalog 的 `9`，以颜色 trace 和同一目标空间的参考变换验证。页 1 误选 `9`、页 2 被第 1 页的转换缓存污染即失败。既有两张 Poppler PNG 的哈希相同，该输出无法区分所走路径。［EC3 §14.11.5 824/839］

字节交叉核验记录如下。长度与位置单位为 bytes，偏移从 0 起算。

| PDF 样例简称 | 文件长度 | 头位置 | `startxref` 逻辑值 | xref 容器位置 |
|---|---:|---:|---|---|
| Simple | 5211 | 0 | 4851 | 4851 |
| offset start | 5264 | 656 | 4248 | 4904 |
| incremental save | 5607 | 0 | 4287、5342 | 4287、5342 |
| UTF-8 annotation | 4504 | 0 | 4206 | 4206 |
| utf8-test | 13926 | 0 | 13258 | 13258 |
| image with BPC | 8989 | 0 | 8589 | 8589 |
| page level output intent | 10538 | 0 | 10137 | 10137 |

增量样例的对象 1 两次出现于字节 20、4779，对象 6 两次出现于字节 2878、4876。BPC 样例图像对象 6/7 的 JPEG 流均为 1466 bytes，SHA‑256 为 `75458a170b972a71b8e8ebbd14468e6aaf5119f521fbee091c53bc0f24aeab5c`。页级输出意图样例的 ICC 对象 9/10 分别为 560、1992 bytes，均在各自的流内偏移 36 处含 `acsp`。SHA‑256 分别为 `304f569a83c1e5eddaddac54e99ed03339333db013738bb499ab64f049887e28` 和 `362761d7c9d7b3ae4323d03cb80993b4eb56b70a6bbdc463fa2f42556b8653b6`。

### 9.2 EPUB · 浏览器/WebView、原生能力与锚点

每例从 container → OPF → manifest/spine → 内容后端。引用的路径相对于 `knowledge/data_room/raw/epub/epub-tests/tests/<用例 ID>/EPUB/`，并可用 `epub-test-catalog [CASE: ID]` 回查。以下源文件判据已核对。宿主后端按同样的几何和锚点验收，逐步为原生后端启用能力。

1. **pkg-spine-progression_rtl。** `package.opf:7–9,19–31` 载入四项及 rtl，且无 FXL 声明。保持导航/逻辑顺序 1→2→3→4，页面相对位置由右至左。Next 从第一项到第四项，锚按 occurrence 生成，CSS 正常布局。改变输入映射不会改变 spine 或文字方向。页序翻转、第四页在第三页右边或强制直排即失败。末页所述右移暂作独立观察项。［`nav.xhtml:8–11`，`content_004.xhtml:7–8`］
2. **css-epub-writing-mode。** cascade 逐文档解析前缀；三个内容项依次为横排、从右开始直排、从左开始直排。用相同文本节点范围比较几何（行轴、列起点）和重排后命中。如三项输出方向相同、列起点颠倒或局部书写模式改变全局页序，即失败。［`content_001.xhtml:8–10`、`content_002.xhtml:5–8`、`content_003.xhtml:5–8`］
3. **css-epub-text-orientation。** 根元素有两种 writing-mode 声明，前缀 text-orientation 分别为 mixed、upright、sideways、sideways-right。按层叠样式和字符属性进行塑形/摆放，保留文本簇与变换的回指。mixed 下英文侧转、日文竖排；upright 下英文直立；两种 sideways 均使英文和日文侧转。同一竖排列把四段画成相同朝向，或视觉命中落到错误字符，即失败。分别保留一种 writing-mode 的对照列入补证。［`content_002.xhtml:5–20,26–34`］
4. **lay-fxl-page-spread-right。** 包声明 pre-paginated，第一页有 `page-spread-right`，viewport 900×600，无显式 spread。开启合成跨页后，按 ICB 裁剪并按槽位缩放，第一页落右槽，目录/点击回到 spine 第一次实际出现。左槽可留空，空槽无可持久化内容。第一页落左槽、单项被动态拆页、相邻 FXL 槽有间隙或空槽劫持锚即失败。［`package.opf:15–18,29–34`、`page_001.xhtml:3–8`；另见 3.4 改名案例］
5. **cnt-css-fonts_ot。** `@font-face` 读取 manifest 中 `fonts/FrankyToys.otf`，按字体表识别，塑形结果保留字体实例及 cluster。原始字体 SFNT 签名 `00 01 00 00`，含 glyf/loca、GSUB/GPOS/GDEF。该夹具可覆盖 OpenType TrueType 轮廓路径，CFF/CFF2 另测。正文测试行应由目标字体绘制且可定位。静默 fallback、按扩展名强行判为 CFF 或文本锚漂移即失败。［`package.opf:15,20`，`content_001.xhtml:4–20`，原始字体表］
6. **cnt-mathml-support。** XHTML 的 MathML 命名空间、`msup` 与 alttext 进入 MathML 后端，保留公式节点及语义/选择锚。公式可见，上标 2 明确抬升；点击公式可回指相应文档节点。扁平成普通文字、仅显示 alttext 或上标处于基线即失败。［`content_001.xhtml:6–20`］
7. **cnt-svg-css。** manifest 指定独立 SVG；解析 viewBox、内部 style、`.fil0` 与 `url(#star)`，SVG 元素与几何相互回指，含文本节点可搜索。图案路径应有重复星形填充；只显示纯色/空白、误将内部 CSS 剥离、节点命中在错误坐标即失败。与 inline/reference 两个用例配对验证样式隔离。［`package.opf:14,18`、`content_001.svg:1–25`］

<a id="gaps"></a>

## 10. 待核验事项与补证计划

| 缺口 | 补证与验收动作 |
|---|---|
| EPUB 3.4 正文及条款映射 | 固定对应 EPUB/RS 正文、修订和有效锚点，核对 33 个需对应版本的引用与 13 个未精确匹配的 3.3 引用。其中 2 个在另一份 3.3 文件有同名锚（`#page-spread-center`、`#sec-linked-records`）。SVG 引用测试中 `#confreq-rs-css-embed-ref` 的语义候选为 `#confreq-svg-rs-css-embed-ref`，RTL 用例的 `#confreq-rs-spine-progression` 仍需溯源。核对新旧测试键及判据。 |
| PDF 1.7 正文及特性差异 | Adobe 授权副本与本地文件同哈希且 `copy:no`，另一取回路径失败。取得可检索的获授权正文，再对照旧版加密、权限、坐标、过滤器、混合和签名义务。补充旧版加密算法向量、新版 R6/认证/权限篡改、Public-key、不同 Crypt filter、xref 混合、签名与增量组合。 |
| Font / CFI / Unicode | 用一手 Microsoft Typography 和 CFF/CFF2 规范以及真实字体夹具验证表与脚本。冻结 EPUB CFI 文法/偏移互操作、Unicode 对应版本 LineBreakTest 和 CLReq 地区差异，补 PDF UTF-16BE、PDFDocEncoding、语言 escape、损坏字符串和内容字形编码夹具。 |
| Adobe 和 LCP | Adobe 混淆 URI/算法和真实旧 EPUB 向量、本地两份 IDPF 测试无法验证的 Adobe 路径。LCP 获取对应版本的技术规范、测试许可证及已获许可的测试配置，确认撤权、口令、跨平台密钥边界和缓存行为。PDF 旧专有值对照一手扩展文本。 |
| 脚本与 Web/iOS/Desktop 隔离 | 依据各平台目标浏览器实测 origin、scheme、SW scope、跨 frame 和全类型外网请求阻断；对照 B.4.1.1 未知特征值与 WebIDL boolean 的表述。测 `DOMContentLoaded`、嵌套初始化、scroll 模式、fallback、无持久存储与回收。对无 WebView 墨水屏选择可证明能力范围。 |
| RTL 与设备 | 录制键盘、手势和无障碍输入到逻辑 Next/Previous、物理位置和实际页序的映射；增加 PPD 显式/缺省/default 和 FXL 计算方向冲突夹具。选定参考设备、固件、刷新波形和阈值，实测低内存、低 CPU、灰阶和局刷。 |
| 纯 Rust 成像及 CMS / OCR | 增补 JPX/JBIG2/CCITT 的正常、组合和损坏图片，以及 Type3/CFF、透明组、spot/overprint、Shading/Pattern、ICC v2/v4 和 ISO 18619 标准及参考向量。取得本地合法用例和可比较的目标色域，复测 Poppler 两页 PNG 相同但 profile 不同的路径。冻结离线 OCR 测试语料、模型许可、语言基准与跨平台误差界；另测隐藏文本、结构树、旋转和标注重定位。 |

补证与实现验证以固定源提交、可复查夹具、应用能力矩阵、构建配置和执行记录闭环。现有上游报告、qpdf 字节检查和 Poppler 预览均为本地证据，Hebi 通过数从实现后的运行结果累积。

<a id="sources"></a>

## 11. 本地来源入口

- 查证协议、原始资料入口、方向歧义和候选缺口。 [查证协议](../knowledge/wiki/SKILL.md) · [知识索引](../knowledge/wiki/_index.md) · [优先核对事项](../knowledge/wiki/escalations.md) · [覆盖缺口](../knowledge/wiki/open_questions/raw-coverage.md)
- EPUB 规范、夹具、报告及其索引。 [EPUB 3.3](../knowledge/data_room/docs/epub-33.txt) · [阅读系统 3.3](../knowledge/data_room/docs/epub-rs-33.txt) · [用例](../knowledge/data_room/docs/epub-test-catalog.txt) · [用例 JSON](../knowledge/runs/expansion-01/epub-cases.json) · [上游报告目录](../knowledge/data_room/docs/epub-report-catalog.txt)
- PDF 两版节号、正文核验、样例及独立预览。 [条款对照](../knowledge/data_room/docs/pdf-section-crosswalk.txt) · [EC3 核验记录](../knowledge/data_room/docs/iso-32000-2-ec3-layout-facts.txt) · [EC3 文本字符串](../knowledge/data_room/docs/iso-32000-2-2020-ec3.txt) · [EC3 原文](../knowledge/data_room/raw/pdf/ISO_32000-2_sponsored_EC3.pdf) · [样例对象](../knowledge/data_room/docs/pdf20examples-catalog.txt) · [UTF-8 样例](../knowledge/data_room/docs/pdf20examples-utf8.txt) · [Poppler 观察](../knowledge/data_room/docs/pdf-poppler-observations.txt) · [PDF 1.7 副本检查](../knowledge/runs/expansion-01/pdf17-source-check.json)
- 排版与 OpenType。 [UAX #14](../knowledge/data_room/docs/uax14.txt) · [CLReq](../knowledge/data_room/docs/clreq.txt) · [Microsoft Typography](../knowledge/data_room/docs/microsoft-typography.txt)
