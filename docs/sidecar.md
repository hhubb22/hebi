# 保存和恢复阅读进度与批注

EPUB 和 PDF 共用 [`hebi::sidecar`](../src/sidecar.rs)。用已登录用户的 `user_id` 和 [Reader](../src/session/reading.rs) 的 `identity().clone()` 构造 `Scope`。用户、书库文档 ID、修订类型和修订值共同隔离数据。原生宿主在存储执行器上调用阻塞接口 `FileStore::open(directory, scope)`，传入已存在的私有目录，不传出版物路径。Web 宿主在可信阅读器源的 IndexedDB 事务中操作 `Journal`。两者都不修改出版物。

## 只保存实际显示的位置

为随画面提交的几何类型实现 [`Geometry`](../src/sidecar/reading.rs)：`position` 返回原生内容锚，`select` 把命中转换成选区锚及可选上下文，`project` 把锚映射到当前画面，不在本帧则返回 `None`。不要保存布局页号、屏幕像素或 `FrameId`。

1. 按[阅读会话流程](navigation.md)取得稳定修订。`progress(access)` 返回上次保存的 `Locator` 或 `None`，仍需用格式后端核实原生锚。临时修订调用 `progress`、`start_progress` 或 `queue` 均返回 `Error::Relocate`，即使重开后临时字符串一样也不能直接恢复。可用 `SaveQueue::new(scope)` 在原快照上新建批注；修订变化后通过 `history` 取回草稿，用当前内容验证候选并调用 [`Locator::resolve`](../src/locator.rs) 重新定位。不能确定唯一匹配时不要自动迁移。
2. 当前阅读实例调用一次 `start_progress(access)` 并等事务完成。所有参与记录的视图在同一呈现队列共享返回的 `ProgressWriter`。新写者接管时旧写者失效，已存位置保留。
3. 实际显示成功后用 `reader.confirm_progress(view, frame, &mut writer, now)` **代替** `confirm`，不要两者都调。过时、重复或跨视图回调返回 `Ok(None)`。只有 `Ok(Some(update))` 才派发 `save_progress(access, &update)`。定位错误不回滚已经显示的画面。
4. 存储按写者代次和确认顺序比较，不比较书中位置。旧写入或重复写入返回 `Ok(false)`，用户主动回翻则可以更新进度。换进程或页面后重新取得写者。

## 从确认帧建立高亮

在视图之外保留 `store.queue(access)` 返回的 `SaveQueue`。它按最后一次成功版本恢复未删除的高亮，不会用冲突草稿覆盖正文上的高亮。

1. 交互事件携带当时的 `frame`，调用 `reader.highlight(view, frame, hit, edit, &mut queue, now)`。待显示的下一帧不能命中，旧帧仍在屏幕上时只能命中旧帧。过时事件返回 `Error::Stale`，未命中返回 `Ok(false)`，入队成功返回 `Ok(true)`。
2. 按 `queue.pending()` 的顺序派发操作，原生用 `commit`，Web 用事务内的 `apply`。事务完成后把回执交给 `queue.acknowledge(&receipt)`。`queue.state(note_id)` 区分 `Pending`、`Saved { version }` 和 `Conflict { actual_version }`。核对作用域、操作 ID、批注 ID 和预期版本；迟到回执只结清对应操作，重复回执不再生效。
3. 用 `reader.project(view, &queue, note_id, now)` 生成投影。绘制前再调用 `reader.overlay(view, &queue, &projection, now)` 检查许可、帧、操作和保存状态。返回 `None` 就丢弃；重排、翻页确认、编辑或保存状态改变后重新投影。

翻页、重排、关窗和关闭会话不取消已提交事务。队列本身在内存中，不承诺恢复进程退出前尚未提交的操作。若要求恢复待办，宿主须另行按同一授权边界持久化待办并限制容量。

## 提交与对账

1. 每次编辑生成新的 `operation_id`。新建 `Change::Put` 用新的 `note_id` 和 `expected_version = 0`。空 `user_input` 可表示纯高亮。修改提交完整的新内容和 `Locator`，删除用 `Change::Delete`，两者都传入最近保存的版本号。
2. `commit(access, operation)` 返回 `Receipt`。`Saved { version }` 表示版本已前进；`Conflict { actual_version }` 表示本次草稿也已保存，但没有替换当前版本。`history(access)` 按提交顺序返回全部记录；按 `note_id` 取最后一条 `Saved` 即当前状态，若为删除则不显示。删除标记永久占用此 ID；重新创建须分配新 ID。
3. 冲突时，按 `actual_version` 找到当时成功的版本，与冲突记录中的草稿并列显示（0 表示尚无版本）。用户合并后以新操作 ID 和当前版本另行提交。
4. 回执丢失或 `Io` 错误时，重开**原作用域**并用 `receipt(access, operation_id)` 只读对账。未查到且仍有批注权限时重发原操作；即使已有后续版本，也会得到当时的回执。复用同一操作 ID 改写内容会返回 `ReusedOperationId`。

## 授权边界

`Access::Public` 仅适用于无任何限制的公开来源。受保护来源用 `Access::Protected`，传入对应会话、租约、单调时钟和宿主核实的存储加密状态。宿主必须将用户、快照、许可域与私有目录绑定，并让撤权与发布串行执行。不能把书内脚本传入的身份、路径或权限当作宿主授权。

- `reader.storage_access(&clock, encrypted_storage)` 绑定当前会话。进度与只读对账检查 `Read`，批注提交检查 `Annotate`。只有 `Copy` 获准且宿主已确认使用加密隔离存储，受保护的原文引用才可保存、返回。`Reader` 的进度采集和高亮入队不假定存储已加密，对受保护来源只保留结构锚。适配器本身不加密；宿主须保证同一授权域下已有数据、临时文件及备份始终受到同等保护。
- `user_input` 只放用户输入，原文放在 `Locator.context`。禁止在 ID、资源名、待办队列或日志夹带引用。没有提取权限时，写入前移除上下文、EPUB CFI 方括号断言及 PDF 两端不透明目标，保留结构坐标；冲突草稿同样处理。读取历史时重新裁剪，不会向低权限会话返回旧引用。重试只比较两次授权均允许的字段，不把被裁掉的原文或其摘要作为去重依据。

## 存储条件与验证

[`FileStore`](../src/sidecar/file.rs) 用独立锁文件串行化同一作用域的读写。每次加锁后读取最新快照，在同目录写入并同步完整候选，关闭文件句柄、复核租约后用 `rename` 替换，Unix 额外同步目录。未发布的临时文件下次持锁时清理。要求所有写者遵循同一锁协议，文件系统支持原子替换；不适用于网络共享盘。Windows 未通过标准库同步父目录，不承诺断电后的目录持久性。

快照包含 `HSC1`、SHA‑256 校验和与 JSON 日志。校验和只检测损坏，不抵御恶意修改。遇到损坏或未知版本返回 `Corrupt`，不得自动清空重建。每个标识限 4096 UTF‑8 字节，用户输入和编码后的定位各限 1 MiB。每个作用域的完整快照限 16 MiB，包含进度、历史版本与冲突；超限返回 `TooLarge`，不自动淘汰回执。

[`IndexedDB` 适配器](../examples/web/sidecar.js) 的 `transact` 在一个 `readwrite` 事务内读取、同步执行 WASM 变换、写入并提交。`exchange` 传递 JSON 消息和独立的二进制内容。`Journal::from_image` 和 `image` 与原生共用字节格式，不在 JS 中往返解析持久化的 64 位数。只有键不存在时才新建日志。授权回调要按当前许可在读取、暂存、发布和交付时复核；`put` 成功不等于提交，只有 `oncomplete` 后才向调用者交付。提交后交付失败也按原操作 ID 对账。[固定许可提供者](../examples/sidecar.rs)仅供测试，[Web 阅读器](web-host.md)只处理公开内容。

## 复现

在仓库根目录执行 `cargo test --locked --test reading --test sidecar`。可控帧测试覆盖进度乱序、临时修订、命中、重排、版本变化、关闭和权限，不依赖实际排版。另将 `HEBI_EPUB_EXAMPLES` 指向包含 `pkg-spine-progression_rtl.epub` 的目录，`HEBI_PDF_EXAMPLES` 指向包含 `PDF 2.0 with offset start.pdf` 的目录，执行 `cargo test --locked --test reading --test sidecar -- --include-ignored`。[测试](../tests/sidecar.rs) 还会核对两种样本在每次提交或重试后的源文件摘要。

备好 `wasm32-unknown-unknown` 目标、Node.js、`target/web-test` 下的 Playwright Core 与配套 Chromium（见 [Web 宿主](web-host.md) 的离线安装命令），运行：

```sh
cargo build --locked --release --example sidecar
cargo build --locked --release --target wasm32-unknown-unknown --example sidecar
node examples/web/sidecar.mjs
```

[同一组行为测试](../examples/web/sidecar.mjs) 通过独立原生进程和真实浏览器页面分别提交、重试、并发编辑、合并并重开。两端都应恢复 4 条记录、当前版本 3、冲突 1 条，原始存储不含被禁止的引用。浏览器还在 `put` 后撤权验证回滚，再在提交后拒绝交付并换页核对版本 4。退出码 0 表示断言通过；不覆盖浏览器清除站点数据、存储驱逐或设备断电。
