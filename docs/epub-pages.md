# 无 WebView 的 EPUB 离散翻页

[`epub::pages::Pager`](../src/epub/pages.rs) 把[静态章节](epub-static.md)排成[文字行](epub-lines.md)，按实际行高或列宽切页，再向 [`navigation::View`](navigation.md) 提交一组 Gray8 瓦片和同帧命中几何。它使用 CPU 字形轮廓，不依赖浏览器或预制页面图。此入口直接使用 `Publication`，不改变 `session::reading::Reader` 按章节派发的接口。

## 从打开到确认显示

1. 让同一固定字节源对应的 `Session` 到达 `Ready`。为每个表面创建一个 `Pager::new(&publication, access, identity, options, &cancel)`。`identity` 来自本次打开，不从旧记录推断。`access` 取 `chapter::Access::Public` 或带当前时钟值的 `Licensed`。默认 `Options` 为 600×800 像素、16 px、单页；中日文需要提供覆盖正文的 TrueType `fallback`。创建时只排首屏涉及的章节。
2. 在串行执行器调用 `pager.render(access, [256, 128], &cancel)`。两个数字是瓦片最大宽高，边缘瓦片可更小。返回 `Some(id)` 时复核授权，取 `pager.view(access)?.pending()` 中同一 `id` 的 `pixels` 和 `geometry`。按每块 `Surface::origin()`、`layout()` 和 `bytes()` 合成；原点和几何都用整屏左上角坐标，向右、向下为正。`None` 表示没有新任务，不要重复提交。
3. 设备真正显示成功才调用 `pager.confirm(access, id)`。只有返回 `true` 才更新进度和命中；旧回执及重复回执无效。未显示前用 `redraw()` 可重新派发。若设备画面已经不可信，调用 `suspend_hits()`，下一次成功确认后恢复命中。切源、撤权或关闭时同步遮蔽表面，丢弃 `Pager` 和宿主副本。许可调用须在交付时重新取 `now`。
4. 调用 `next_page()` 或 `previous_page()` 改变逻辑目标，重复步骤 2、3。`View::paginating` 逐个发现源页界；连按两次前进可以只调用一次 `render`，中间页无需绘制或显示。按线性 spine 顺序跨章，跳过非线性项，重复资源按 `OccurrenceId` 区分。RTL 不反转逻辑顺序，也不自动改为竖排。

## 内容锚、点击和高亮

- `displayed().position` 是本屏所占的逻辑页，按阅读顺序排列。`Boundary.source` 从本页首个排版簇的起点到末簇终点，左闭右开。`Mark.path` 从原始 `html` 计算，`utf16` 是该文本节点内的 UTF-16 码元偏移。`Page.path` 是实际 XHTML 成员名。空白按行布局规则折叠，隐藏文字和折叠掉的行边空白不产生点击框。
- `pager.progress(access, &cancel)` 返回已确认画面首个可见文字簇起点的 `Locator`，未显示或无文字时为 `None`。点击用 `pager.hit_test(access, [x, y], &cancel)` 取得簇的完整范围，支持跨行内节点的组合字符。先判半开排版框，再查字形伸出的墨迹包围盒；点像素时传中心坐标。二者均不附带引文。只需即时几何时可直接查 `view.hit_geometry()` 上的 `Geometry::hit_test`。
- 用 `pager.project(access, &locator, &cancel)` 取得当前已确认画面中与源范围相交的簇矩形，交给宿主画高亮。跨页范围在每一页重新投影。点按 `Before` 或 `After` 依附相邻字符。未出现在本屏的范围、暂停的命中或未确认的首帧给出空列表。原文映射会重建[CFI 索引](epub-cfi.md)，核对文档、修订、出现项、CFI 和源端点，不信任外部记录的几何。重开或跨修订时先按索引说明验证、迁移记录。
- 改变 `size`、`font_size`、`fallback` 或 `mode` 后调用 `pager.reflow(access, options, &locator, &cancel)`，再渲染并确认新帧。可重排正文在目标字素前重新断行、断页，前文留给后退页；不会把原来的屏幕页号当作进度。横排按高度叠行，竖排按宽度叠列；`VerticalRl` 从右起，`VerticalLr` 从左起。局部书写模式变化另起页，放不下单个簇时缩小其所在页。`mode: None` 使用作者方向。

重排会从书首重算至目标的页界，以便后退。成功时替换旧 `View`，此前的回执失效；新帧确认前请保留已保存的进度。失败时保留旧视图。定位与重排可能重读 OPF、XHTML 和资源，不宜放在界面事件回调中直接执行。

## 固定版式和缺项

预分页 XHTML 以作者 `viewport` 为画布，一项一页，不按设备宽高重新分行。按宽高比等比缩放，裁剪到页面边界，命中与高亮用同一变换。支持根或正文底色、简单绝对定位块的 `left`、`top` 像素偏移。默认单页居中。设 `spreads: true` 时才尝试合成；遵循 `spread`、`page-spread-*` 和推进方向，不把空槽加入阅读顺序。两页各自贴住中缝，留白在外侧。居中页、禁止跨页或不符合朝向要求的项目仍单独显示。

只读静态替代，不执行出版物脚本。`Page.missing` 汇总该章被过滤或不支持的 CSS、脚本、图片、字体替代、缺字及局部资源错误。`fallback` 非空表示采用了作者替代资源，可查看原因及实际路径，不能把替代文本伪装成主资源 CFI。没有可用替代时，SVG、MathML、缺失固定视口等会返回 `Error::Chapter(chapter::Error::Unavailable(...))`，不自动跳章。当前不做图片解码、完整 CSS 盒模型、复杂定位、双向文字重排、SVG 或 MathML 绘制；缺项标志不是逐条样式诊断。

## 预算与复验

布局缓存按章计费，默认 8 MiB；按最近使用顺序淘汰。`cached_bytes()` 反映排版数据的估算费用，共享轮廓按每次使用计。`set_cache_bytes(0)` 立即丢弃缓存，翻回时从同一快照重算。导航页界、执行器工作区、已提交与显示中的帧另计；这里不保证进程峰值。单章仍受文字行和静态章节限额约束。最多发现 65,536 屏，每帧最多 4,096 块，`frame_bytes` 默认限制单帧紧排 Gray8 像素合计 16 MiB。分块不会减少整帧像素总量。取消或绘制出错不提交半帧，重试使用新令牌。

在仓库根目录运行 `cargo test --locked --test epub_pages`，离线用例检查快速前进、重排后逐簇核对 56 个正文码元、跨节点和非 BMP 点击、静态替代，以及丢弃布局后分块与整幅像素一致。按[样例说明](m1-fixtures.md)准备 W3C 打包目录并设置 `HEBI_EPUB_EXAMPLES` 后运行：

```sh
cargo test --locked --test epub_pages -- --include-ignored
cargo test --locked --test epub_lines -- --include-ignored
```

[真实分页测试](../tests/epub_pages.rs)使用 `pkg-spine-progression_rtl`、`css-epub-writing-mode`、`lay-fxl-page-spread-right`、`cnt-svg-css` 和 `cnt-mathml-support`。固定版式样例的 900×600 视口在 1001×300 屏幕上缩为 450×300；首页左槽为空，右槽从 `x=500.5` 开始。第二屏逐行核对中缝两侧像素。改为 450×400 单页后四项各占一屏，上下各留 50 像素。这些测试验证 Rust 帧与模拟回执，不代表物理墨水屏已实测。
