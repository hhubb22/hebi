# 多视图导航与帧提交

**阅读进度以已确认的画面为准。** 每个活动表面独立持有一个 [`View`](../src/navigation.rs)。已知阅读顺序时，两个视图可用同一份 `Arc<[Locator]>` 创建。`next_page()` 和 `previous_page()` 遵循逻辑阅读顺序，物理手势的映射交给宿主。宿主在提交队列上串行处理导航、失效和回执。

## 从只读文档到已显示帧

使用 [session::reading](../src/session/reading.rs) 时，宿主让 `Reader` 管理各视图，执行器持有格式根和固定的 `ByteSource`。`Ready` 只表示格式根可用。首屏、进度和命中都要等实际显示确认。加密 PDF 使用单独的 [Standard R6 执行器](pdf-standard.md)，不走下述 `Document::load`。

1. 给 `BudgetedSession` 发送 `Open`。在执行器上用 `Document::probe` 识别源，按宿主策略回报 `Public` 或 `Protected`。受限来源先走 `Unlock` 和许可请求，不能把需要授权的源当成公开文档。
2. 收到 `LoadRoot` 后在执行器上调用 `Document::load`，传入书库的 `document_id`、可信存储版本（可选）和许可，取得 `Reader` 与 `Content`。没有可信版本时，`Reader::verify_revision` 按预算派发摘要任务，执行器用 `run(&content)` 每次读取至多 64 KiB，`bind_revision` 仅接受当前任务的 SHA-256。临时标识只在本次打开内使用，不凭同名、同长度或相同临时字符串恢复记录。
3. 用 `attach` 建立视图，`navigate` 改变目标，`dispatch` 预留预算并返回任务。`GoTo` 的下标从 0 起，指向 EPUB 的线性阅读顺序或 PDF 的页树顺序。任务带有取消信号，按原样传给 `Content::read` 及后续读取。EPUB 的目标是具体的 spine 出现项，PDF 的目标是页对象；都不是排版后的屏幕页号。
4. 通过 `complete` 一次提交画面与命中几何。显示前检查 `view(id, now)` 和 `pending()`，实际显示成功才调用 `confirm`。需要[保存进度和高亮](sidecar.md)时改用 `confirm_progress`，同一帧只确认一次。`in_flight` 要覆盖保留的画面和几何；宿主另持缓冲时，须在 `complete` 前调用 `lease`，用完后 `release`。超预算时保留原请求，等有额度再派发。
5. 关窗调用 `detach`。关闭文档、换源或撤权时立即遮蔽表面，向 `invalidate` 交付相应事件。宿主应在许可到期时主动发撤权事件，不等下一次交互。即使已取消，执行器仍要向原 `Reader` 交还任务：未生成帧时用 `complete(&job, None, now)`，摘要仍用 `bind_revision`。等 `reserved().total()` 降至零后再销毁会话。

## 快速翻页

| 事件 | 当前目标 | 显示进度和可命中几何 |
| --- | --- | --- |
| 创建视图，渲染 A | A | 无 |
| 提交 A 后收到成功显示确认 | A | A |
| 前进并提交 B | B | A |
| 再前进，C 替代 B | C | A |
| C 的画面和几何已提交 | C | A |
| 收到 C 的成功显示确认 | C | C |
| 旧 B 的渲染结果、重复确认到达 | C | C |

- `request()` 返回待渲染的帧标识，调度器按标识只派发一次。布局失效或提交失败时，用 `redraw()` 为当前目标重新派发。即使锚未变，先前的标识也不能再次提交。
- 页界未知时，用 `View::paginating(first)` 从首页开始。连续输入累积到 `target_index()`。按 `boundary()` 的标识和已知末页逐一计算下一页，以 `resolve(id, Some(position))` 交还。到达书末用 `None` 截止。每步重新检查待分页或待渲染工作。A 上连按两次前进时，依次求出 B 和 C 的起点，只渲染 C。
- `submit(id, pixels, geometry)` 一次交还同一渲染任务的像素与命中映射。宿主在交付设备前再次核对权限、表面和 `pending()` 的标识。设备仍在使用的缓冲由宿主持有独立租借，逻辑取消不会替设备归还。
- 实际显示成功且 `confirm(id)` 返回真后，从 `displayed()` 返回的帧取出 `position`，[保存阅读进度](core.md#保存和恢复位置)。命中测试使用 `hit_geometry()`。
- 关闭、撤权或源变化时，宿主同步遮蔽内容并调用 `close()`。重新打开时创建新视图。标识仅在当前进程内使用，不写入阅读记录。

## 视图与面板的联合确认

把视图的 `FrameId` 作为 [`Panel::queue` 的凭据](eink.md#提交与确认)。每个面板只允许一笔在途提交。设备提交编号和视图帧编号分开使用。

| 面板事件 | 宿主动作 |
| --- | --- |
| 设备确认已刷新 | 将设备提交编号交给 `Panel::confirm`。仅当返回 `Some(frame_id)` 时，才调用 `View::confirm(frame_id)`。返回 `None` 表示回执重复或不匹配，直接忽略。 |
| 面板确实显示了 B，视图已改为请求 C | 面板以 B 更新物理基准，视图拒绝确认 B，进度停在 A。立即调用 `suspend_hits()`，等 C 确认后再恢复命中。 |
| `poll()` 返回 `NoUpdate(frame_id)` | 设备像素相同，仍要调用 `View::confirm(frame_id)`。同一物理页上不同锚点可能对应相同像素，命中几何和阅读位置仍需切换。 |
| `Panel::timeout(id)` 返回真 | 调用 `suspend_hits()`。先排空或复位设备，再调用 `resynchronized()`。等全刷成功且视图接受确认后恢复命中。 |

实际分页、许可校验和物理面板驱动由调用方提供。每个窗口单独管理视图。即使两个窗口显示同一本书，也不能把一个视图的回执交给另一个视图。

## 复验

在仓库根目录执行 `cargo test --locked --test navigation --test reading`，验证连续导航、双视图取消、迟到与重复确认、同名换源、许可到期和预算归还。按[样例说明](m1-fixtures.md)准备外部语料后，运行 `python -B scripts/verify_m0.py`，还会通过[会话测试](../tests/reading.rs)读取 RTL EPUB 第三章和 offset PDF 第 4 号页对象的第 6 号内容流。测试用可控呈现器回报帧，未验证真实排版或物理面板。
