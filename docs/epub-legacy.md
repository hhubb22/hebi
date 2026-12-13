# EPUB 2 的字符编码、文档类型与资源别名

[PS-276](https://linear.app/kakenhe/issue/PS-276) 以 ZIP 成员为单位解码。容器、OPF、NCX、XHTML 和外部 CSS 可以各自选择编码。打开、挂载和建立 CFI 时都从同一份固定源读取，原件字节和修订摘要保持不变。

## 标准路径

[OPS 2.0.1 的 1.3.6、1.4.1.5 和 1.4.2 节](https://idpf.org/epub/20/spec/OPS_2.0.1_draft.htm)、[OPF 2.0.1 的 1.3.4 与 1.4.1 节](https://idpf.org/epub/20/spec/OPF_2.0.1_draft.htm)规定了 UTF-8 和 UTF-16 的读取要求。按 [XML 1.0 第 4.3.3 节](https://www.w3.org/TR/xml/#charencoding)处理字节序标记（BOM）与编码声明。以下行为在严格和兼容模式下相同。

- UTF-8 可有或没有 BOM。UTF-16 须有 `FE FF` 或 `FF FE`，分别表示大端和小端。XML 声明可省略，若有则使用 XML 1.0。编码名忽略大小写，须与字节匹配。当前仅接受 `UTF-8` 和 `UTF-16` 两个标签。外部 CSS 单独检查开头的 `@charset "…";`。
- [解码器](../src/epub/text.rs)拒绝不完整码元、未配对代理项、NUL、重复 BOM 以及冲突或未知的编码名。XML 转码前后各限 4 MiB，节点上限 100,000，深度受 128 层检查约束。章节的 16 MiB 累计预算包含 XHTML 和 CSS 转成 UTF-8 后增长的字节。
- EPUB 2 只在 XHTML 正文和 NCX 目录的序言中分别识别对应的 XHTML 1.1 和 NCX 2005-1 外部声明。允许 XML 空白、单双引号、前置注释和处理指令。根名、公开标识和系统标识按[固定清单](../src/epub/publication/epub2.rs)匹配。保留 XML 预定义实体和数字字符引用，禁止内部子集、外部实体、网络加载及自定义实体展开。依赖外部 DTD 的 `&nbsp;` 等命名引用仍不支持。这里不做完整 DTD 有效性校验。
- [EPUBCheck 的公开 XHTML 用例](https://github.com/w3c/epubcheck/tree/6000e8e2e9d2625af371bad953993772f0dd8860/src/test/resources/epub2/files/ops-document-xhtml)提供了常规声明、错误公开标识、预定义实体和未知实体的静态对照。本轮没有运行 EPUBCheck 程序。

## 兼容模式额外接受的清单声明

[OPS 的核心媒体类型和嵌入字体要求](https://idpf.org/epub/20/spec/OPS_2.0.1_draft.htm)列出 `image/jpeg` 和 `application/vnd.ms-opentype`。以下拼写选自 calibre 的[封面处理](https://github.com/kovidgoyal/calibre/blob/b65e4e8ac81bca5d5fac9befa5c407e8f673ce38/src/calibre/ebooks/oeb/polish/cover.py#L136)和[字体列表](https://github.com/kovidgoyal/calibre/blob/b65e4e8ac81bca5d5fac9befa5c407e8f673ce38/src/calibre/ebooks/oeb/polish/utils.py#L71-L75)。这些是 Hebi 对 EPUB 2 的额外规则。EPUB 3 和严格模式均不启用这份别名表。

| 清单原值 | 允许的资源用途 | 核验与交付 |
| --- | --- | --- |
| `image/jpg` | 包内图片 | 核对 JPEG 文件头、帧头中的非零宽高和结束标记，按 `image/jpeg` 交付。仍需宿主限额解码才能确认显示。 |
| `application/x-font-ttf`、`application/x-font-truetype` | CSS 字体 | 核对 TrueType 签名，解析字符映射和 `glyf` 轮廓表，按 `font/ttf` 交付。 |
| `application/x-font-otf` | CSS 字体 | 核对 `OTTO` 签名，解析字符映射和 CFF 轮廓表，按 `font/otf` 交付。 |

清单保留原值。缺少清单项、用途不符、载荷不匹配或只有文件扩展名时不交付该项。IDPF 混淆字体仍须先通过原有的[加密声明检查](epub-static.md)，别名不扩大授权。成功挂载且使用过别名时按章记录一次 `media_type / recovered`。错误编码或伪装二进制的原因为 `bad_encoding`，拒绝的阶段取决于发生位置。可选资源缺失时检查 `Chapter.missing` 与降级诊断，解码超限保留 `limit`。

## 复验

在仓库根目录按 [Web 宿主说明](web-host.md#浏览器复验)准备 Playwright Core 和 Chromium，缓存 Cargo 依赖及 WASM 目标后运行。

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --test epub --test cfi --test reading --test compat --test publication
cargo build --locked --release --target wasm32-unknown-unknown --example web_reader
python3 -B scripts/verify_compat.py > target/compat.json
python3 -B scripts/verify_epub_legacy.py > target/legacy.json
python3 -B scripts/verify_m1.py --case mini --host web --driver node examples/web/reading.mjs
```

2026-12-13 在 Git `42b3a54` 加 PS-276 的独立分支上复验。Linux x86-64，Rust 1.100.1，Python 3.11.2，zlib 1.2.13，Node.js 24.22.2，Chromium 156.0.8078.4。均为公开本地输入，阅读权限为 `public`。Web 资产摘要前缀为 `584976e54831`，WASM 为 `193ed4fcc6a7`。

- [六个新增 Rust 用例](../tests/epub/legacy.rs)覆盖两种模式、两种 UTF-16 字节序、UTF-8 有无 BOM、声明冲突和截断、文档类型错配、实体拒绝、资源伪装及重复 spine 上的高亮重开。限额用例提升 ZIP 膨胀比以单独验证 XML 上限，2,800,002 字节的 UTF-16 输入展开至 4,200,000 字节时被拦截。上述五个 Rust 测试目标共 40 项通过，5 项外部样例忽略。格式、Clippy 和 22 个合成输入的 44 组 WASM 预期均通过。
- [浏览器复验脚本](../scripts/verify_epub_legacy.py)沿用 M1 的 `mini` 正文和锚点，将容器描述、OPF、NCX 和 XHTML 全部编码为带 BOM 的大端 UTF-16。EPUB 2 输入摘要前缀 `8d284bffea7e`，原始 EPUB 3 对照 `1511ef8f2a49`。两者均在首次选中、调大字号、缩窄视口、延迟加载字体、刷新并重开五个阶段核对同一处跨节点高亮。两端始终为 `[3,0,0,3]` 和 `[3,0,1,0,4]`，末项是 UTF-16 码元偏移，选文为 `Blue moon`。
- 另将 [calibre 英文快速入门](https://github.com/kovidgoyal/calibre/blob/b65e4e8ac81bca5d5fac9befa5c407e8f673ce38/resources/quick_start/eng.epub)原件（`9cff6ebae4c0`）交给 `scripts/compat.mjs`。其单引号、小写 `utf-8` 声明可读取。两个模式均走到首章，PS-276 独立构建在 SVG 封面处以 `media_type` 拒绝。该结果不计为封面显示成功，也不代表合入图像支持后的行为。
- 本轮未运行 iOS、Windows、墨水屏或私人样书。未实测旧别名 CFF 字体的宿主绘制。
