# M1 阅读样例和宿主验收

在仓库根目录用 Python 3.10+ 标准库运行。**输入校验不代表阅读通过**。三个宿主分别交付实测结果；没有宿主时，报告为 `mode: inputs`、`actual: null`、`status: not-run`。

```sh
python -B scripts/test_verify_m1.py          # 离线 CI，含正反例，不需要 knowledge
python -B scripts/verify_m1.py               # 自带 EPUB 和两页 PDF
python -B scripts/verify_m1.py --case mini   # 单例，输出 JSON
python -B scripts/verify_m1.py --external    # 本地主样例 4+5，缺文件或内容漂移即失败
python -B scripts/verify_m0.py               # 独立的 7+7 结构回归，另需 Rust 和完整外部语料
```

[清单](../scripts/m1.json)固定文件、操作、画面、命中位置和原文。[运行器](../scripts/verify_m1.py)先校验完整清单，再按范围检查输入。`scope` 为 `controls`、`single` 或 `main`，不能由单例或对照推导主样例达标。`--external` 不联网，不用对照替换缺例。

## 离线导入及预期来源

在 `knowledge/data_room/raw/` 下按表放置指定提交的原始文件，保留上游目录和许可，不提交原件。无需 `.git`。EPUB 复用 [M0 打包](../scripts/verify_m0.py)；`sourceSha256` 对按路径排序的 `UTF-8 路径 + NUL + 成员摘要原始字节` 串再取 SHA-256，仅 XML、OPF、XHTML 将 CRLF 转 LF。PDF 直接对原件取 SHA-256。报告的 `sha256` 总是本次实际输入字节的摘要，复查归档结果时须使用相同的换行和压缩环境。

| 目录 | 版本、来源和授权 |
|---|---|
| `epub/epub-tests/tests/` | [W3C epub-tests 3a702f3](https://github.com/w3c/epub-tests/tree/3a702f311aab5b22f31fbe47aea2b845cb009f08/tests)，[W3C Software and Document License](https://www.w3.org/Consortium/Legal/copyright-software)。按文件名去掉 `.epub` 取展开目录。 |
| `pdf/pdf20examples/` | [PDF Association c20f2c1](https://github.com/pdf-association/pdf20examples/tree/c20f2c17bfcc4baab7cfe62e70fae64caf14d5fa)，[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/)。清单中的 PDF 引文和坐标摘自这些原件，沿用该许可。 |

下表的页序和目录项从 1 起。所有主 PDF 均为单页，核对文字和坐标时以原始内容流为准。

| 单例 | 锚数 | 必须观察到的画面、操作与命中 |
|---|---:|---|
| `rtl` | 5 | 横排，槽位从右向左；连续前进 1→2→3→4，再点目录第 3 项回第三章。含第一章跨段范围。 |
| `writing` | 4 | 前进两次再后退，三项依次横排、从右直排、从左直排；按实际行列和正文反查。 |
| `orientation` | 8 | 进入第二项；mixed、upright、sideways、sideways-right 每列各点「テ」与「T」，顺时针角度分别为 0/90、0/0、90/90、90/90。 |
| `font` | 3 | 选中列表行，三个词反查到该行，实际绘制使用 FrankyToys.otf 的 glyf 轮廓；仅下载字体不算。 |
| `simple` | 2 | 5→6 流，直线、虚线、浅蓝矩形、灰色曲线；查找并选中 `Hello World`。原流有空格，`/MissingWidth 0` 使 W 起点为 (154.672,100)。 |
| `offset` | 5 | 物理 xref 为 656+4248=4904；画面为 `This is a PDF 2.0 document`，查找 `PDF 2.0` 后回指原字形。 |
| `incremental` | 5 | 最新 6 号流在 4876；显示 `PDF 2.0 Words Have Spacing`，`Have` 一次、旧词 `Need` 零次。 |
| `annotation` | 1 | 高亮外观 3 为黄色；(250,218) 显示泰文，(99,218) 不命中。保留四边形顶点原序。 |
| `utf8` | 7 | 标题含非 BMP 字符、标题行与图像可见；三项目录分别到 y=769/717/736，保留方向符、变体和换行。图像区分 ActualText/Alt，另验三行字形。 |

EPUB 的 `occurrence` 是从 0 起的 spine 序号；`start/end` 从 `<html>` 起按原始 `childNodes` 下标（含缩进）走到文本节点，最后一项为 UTF-16 码元偏移，左闭右开。相邻段落间计一个 LF，行内节点直接拼接。PDF 的 `page` 等是对象号，代次均为 0；`glyphs` 是指定流或 MCID 内字串的从 0 起的半开区间。`origin` 为首字形基线原点，按 Td、字号、Widths、MissingWidth 算到 0.001；`quad`、`xyz`、`bbox` 均在原始用户空间。脚本只核对这些定版样例的明文对象，不是通用解析器。

## 接入宿主

按 [Web 宿主说明](web-host.md#浏览器复验)构建 WASM 并准备浏览器。[Web 驱动](../examples/web/reading.mjs)可复验两份自带对照和全部九份主样例。下方最后两条演示如何校验其他宿主另行归档的 UTF-8 JSON 结果数组，仓库不附带这些结果。[iOS 模拟器](ios-host.md)和 [Windows 双窗口](desktop-host.md)的 RTL 与 offset 结果仅覆盖各自的专项检查。`--driver` 必须放最后，可跟命令参数。

```sh
python -B scripts/verify_m1.py --host web --driver node examples/web/reading.mjs
python -B scripts/verify_m1.py --external --host web --driver node examples/web/reading.mjs
python -B scripts/verify_m1.py --external --host ios --results ios.json
python -B scripts/verify_m1.py --external --host desktop --results desktop.json
```

每例调用一次进程。标准输入为一个 JSON 对象：`host`、`case`、临时文件 `path`、`sha256`、有序 `actions`、`phases` 和剔除引文与 PDF 几何答案的 `targets`。按目标定位，在画面上操作并反查源位置，不能回显请求或用预期填实测。标准输出只写一个结果对象；日志走标准错误。`--results` 接受这些对象组成的数组，不能省略必测项。

- 每项回传 `host`、`case`、实际输入 `sha256` 和 `status`。`fail`、`not-run`、`not-applicable` 分别记录失败、未执行、不适用，均不能通过阅读验收。
- `pass` 还须有 `kind: reading`、同一构建标识 `build`、实际画面 `frameSha256`、`config`（字符串 `platform`、`backend` 含版本，另有 `permissions`、`input`、`font`、`color`，以及正数 `viewport: [宽,高]`、`dpr`）。`screen` 和 `operation` 是按清单同名字段采集的实测值，不能仅返回布尔结论。
- `hits` 以阶段名为键，每阶段按 `targets` 顺序提交完整的反查数组，字段与 `anchors` 一致。EPUB 测 `initial`、改字号 `fontSize`、变视口 `viewport`、迟到字体重排 `fontLoad`、重开 `reopen`；PDF 测 `initial`、`zoom`、`rotate`、`reopen`。每阶段逐锚精确核对；重复、遗漏或结构结果都会非零退出。帧采集、真实变换和显示确认由适配器负责，校验器不能单凭摘要证明画面来源。

**本地样例结果**：两份自带输入与九份定版语料均通过原文和位置核对（主 EPUB 20、PDF 20）。`simple` 摘要前缀 `296d2a0b2ce1`；无适配器时阅读 `not-run`。离线测试的正例是合成回执，只验证校验规则。下面用两页结构探针代替适配器，即使自报 `pass`，判定仍为 `fail`、退出 1：

```sh
python -B scripts/verify_m1.py --case multipage --host web --driver python -c '
import hashlib, json, pathlib, sys
r = json.load(sys.stdin)
data = pathlib.Path(r["path"]).read_bytes()
print(json.dumps(dict(case=r["case"], host=r["host"], sha256=hashlib.sha256(data).hexdigest(),
    build="probe", config={"backend":"bytes"}, status="pass", kind="structure", pages=data.count(b"/Type /Page "))))'
```

## 对照及补充输入（不计入 4+5 和 20+20）

| 输入 | 来源、授权及适用范围 |
|---|---|
| `mini`、`multipage` | [原创生成器](../tests/fixtures/m1/controls.py)，CC0-1.0。跨行内节点选 `Blue moon`；两页 PDF 前进再后退须显示 First→Second→First，页对象 3→4→3，不能同页平移。 |
| FXL、IDPF | 同版 W3C `lay-fxl-page-spread-right`、`ocf-font_obfuscation` 和 `ocf-font_obfuscation_bis`，沿用上游许可。[IDPF 对照](epub-static.md)要求前一本字体样例还原 Lobster，后一本因标识不同拒绝加载。 |
| 原生横竖排 | [Noto Sans JP 测试子集](epub-lines.md)及其 OFL 许可随仓库提供。真实 FrankyToys 取自主样例 `font`，不得用替代字体冒充。 |
| PDF Type1 / TrueType | [字体对照与授权](pdf-fonts.md)使用 Bitstream Charter 和 Liberation Sans。另测三份未嵌入 Helvetica 的主样例，按文档给定的宽度推进。 |
| 过滤链 | [PDF 流测试](../tests/pdf_streams.rs)使用合成数据，不含外部出版物。 |
| PDF Standard | [R6 授权对照](pdf-standard.md)使用自建 CC0-1.0 的 `page-r6.pdf` 和 `objects-r6.pdf`。内容和角色凭据均为公开合成数据。 |
| 扫描与混合页 | [裁片和混合页对照](../tests/fixtures/ocr/)取自美国《Federal Register》公开扫描件。[离线 OCR](desktop-ocr.md)列出标签、模型许可和断网复测步骤；模型需另行安装。 |
| 翻页与坐标 | 同一[生成器](../tests/fixtures/m1/controls.py)中的 `three_pages()` 用于[乱序回放](sidecar.md#web-翻页与保存竞态回放)，`cropped_page()` 用于[四方向命中](web-host.md#浏览器复验)。 |
| 出版物脚本 | [原创 CC0 样书](epub-scripting.md)只在独立临时上下文中运行。普通 iframe 的[隔离测试](web-host.md#出版物脚本隔离测试)另计。 |
| 面板配置 | [软件回放](eink.md)模拟 600×800 设备，不替代实物。实测时需登记获准使用的设备、固件、分辨率、波形、对齐和电源。仓库不分发固件。 |
