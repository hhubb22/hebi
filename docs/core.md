# 用 Rust 接入 Hebi 核心库

用原生 Rust 接口读取 EPUB 2.0.1 和 EPUB 3 的阅读顺序或 PDF 的页数和首个页对象。接入阅读器时，由宿主管理打开、显示确认和位置恢复。

## 读取一本书的结构

准备好 [Rust 工具链](../CONTRIBUTING.md#本地开发)。下面使用 PDF Association 提供的单页 PDF，也可换成自己的未加密文件。示例将读取上限设为 64 MiB。所有命令都在 Hebi 仓库根目录运行。

在 Git 忽略的 `target/` 下创建独立示例包，引用本地 Hebi。只需初始化一次。这个目录随 `cargo clean` 清理，不要在里面保存项目源码或书籍。

```sh
rustup run 1.100.1 cargo new --bin --edition 2024 --vcs none target/hebi-inspect
rustup run 1.100.1 cargo add --manifest-path target/hebi-inspect/Cargo.toml --path .
```

将 `target/hebi-inspect/src/main.rs` 替换为以下内容。示例用 `expect` 显示出错步骤，实际宿主应按错误类型决定如何处理。

```rust
use hebi::{
    epub::{Container, publication::Publication},
    pdf::Bootstrap,
    source::{Cancellation, MemorySource},
};

fn main() {
    let mut args = std::env::args_os().skip(1);
    let format = args.next().expect("expected epub or pdf");
    let path = args.next().expect("expected a file path");
    let cancel = Cancellation::default();
    let source = MemorySource::from_file(path, 64 << 20, &cancel).expect("read file");

    match format.to_str() {
        Some("epub") => {
            let zip = Container::open(&source, Default::default(), &cancel).expect("open OCF");
            let book = Publication::open(&zip, &cancel).expect("open package");
            let count = book.reading_order().count();
            println!("order={:?} linear={count}", book.progression());
        }
        Some("pdf") => {
            let pdf = Bootstrap::open(&source, &cancel, Default::default()).expect("open PDF");
            let tree = pdf.page_tree(&cancel).expect("open page tree");
            let first = tree.page(0, &cancel).expect("read first page");
            println!("pages={} first={:?}", tree.page_count(), first.reference);
        }
        _ => panic!("expected epub or pdf"),
    }
}
```

用 curl 将[带头偏移的 PDF 样例](https://github.com/pdf-association/pdf20examples/blob/c20f2c17bfcc4baab7cfe62e70fae64caf14d5fa/PDF%202.0%20with%20offset%20start.pdf)下载到示例目录，再打开文件。下载会覆盖同名的 `sample.pdf`。使用自己的书时跳过下载，替换第二条命令末尾的路径即可。

```sh
curl -fL -o target/hebi-inspect/sample.pdf "https://raw.githubusercontent.com/pdf-association/pdf20examples/c20f2c17bfcc4baab7cfe62e70fae64caf14d5fa/PDF%202.0%20with%20offset%20start.pdf"
rustup run 1.100.1 cargo run --manifest-path target/hebi-inspect/Cargo.toml -- pdf target/hebi-inspect/sample.pdf
```

最后一行应为 `pages=1 first=(4, 0)`。`page(0, …)` 按从零开始的索引选取第一页，返回的对象引用 `(4, 0)` 表示对象号为 4、生成号为 0。

要读取 EPUB，将 `pdf` 改为 `epub` 并传入已打包的 `.epub` 文件。例如，一本从右向左翻页且有四个线性阅读项的书会输出 `order=Rtl linear=4`。

### 怎样解释结果

- [EPUB](../src/epub/publication.rs) 的 `spine()` 保留全部出现项，`reading_order()` 仅遍历线性项。RTL 不颠倒逻辑顺序。同一资源出现多次时，用 `OccurrenceId` 区分位置。需要目录时再调用 `toc(&cancel)`。
- [PDF](../src/pdf/pages.rs) 的 `page_count()` 读取页树根声明的页数，`page(index, …)` 按需检查访问路径。用 `effective_version()` 读取考虑 Catalog 后的版本。读取页树不会生成页面像素。
- [字节源](../src/source/bytes.rs)的 `from_file` 在原生平台复制整个文件，复制期间宿主须保持输入稳定。64 MiB 是本例的复制上限。已有字节可用 `MemorySource::new`，远端分段读取由宿主实现 `RangeFetcher` 并固定资源版本。

| 遇到的错误 | 如何处理 |
| --- | --- |
| `Io(NotFound)`、`TooLarge` | 检查工作目录、文件名和大小。先用小样例复测，避免未经预算评估就扩大复制上限。 |
| `InvalidContainer`、`InvalidPublication` | 分别检查 [OCF 容器](../src/epub.rs)和包文档。确认输入为 EPUB 文件，核对 `mimetype`、`META-INF/container.xml` 与清单资源。 |
| `Encrypted` | 本例直接读取未加密 PDF。符合 [Standard R6 支持范围](pdf-standard.md)的文件需先通过受保护会话取得许可，再读取页树。 |
| `Cancelled`、`SourceChanged` | 已取消的令牌不能重用。源变化时放弃旧快照，重新固定版本，再建立阅读位置。 |

## 从打开到显示

示例直接调用解析器。阅读器宿主还需要管理打开实例、授权和视图。有关它们各自持有的状态，见[架构设计](architecture.md#topology)。

1. **固定输入。** 用宿主句柄 `source` 标识快照，将 `Event::Open { source }` 交给 [`Session::step`](../src/session.rs)。每次调用返回后先处理 `cancel`，再执行 `effect` 或处理 `notice`。执行器用原工作 ID 回传 `Event::Complete`。
2. **加载导航根。** 公开内容从 `Probe` 进入 `LoadRoot`。受保护内容先进入 `Locked`，收到 `Unlock` 后请求授权。宿主在 `LoadRoot` 中调用格式解析器，成功后回报 `RootReady`。收到 `Notice::Ready` 后可以开始导航，此时首帧可能还没显示。
3. **提交画面。** 每个视图持有独立的 [`View`](navigation.md)，一次提交同一帧的像素和命中几何。只有显示成功且 `confirm(id)` 返回真，才能从 `displayed()` 取出新的阅读位置。撤权或换源时，宿主立即遮蔽内容、关闭旧视图并处理取消。处于 `Stale` 或 `Failed` 的会话要先关闭再打开。

需要限制内存时，用 [`BudgetedSession`](../src/session/budget.rs) 在派发前预留字节。交出缓冲前登记每个持有者的租借，执行器停止且租借全部归还后才能回收在途额度。关闭后仍要处理迟到的归还。[访问控制模块](../src/access.rs)分别检查操作、许可代次和期限，脚本隔离与离线 OCR 仍需宿主提供实现。

## 保存和恢复位置

以 `Locator` 作为视图位置时，由宿主保存已确认帧的 `position.encode()` 返回的字节。单条记录上限为 1 MiB。EPUB 保留 CFI、资源和源节点端点，PDF 保留页对象引用与默认用户空间中的位置。不要把帧编号、显示页码或屏幕矩形当作持久位置。

重开后由格式后端从新快照重建候选，再用 [`Locator::decode` 和 `resolve`](../src/locator.rs) 核对。未知版本的 `Record::Unknown` 应原样保留。不要把保存记录本身充当已验证的候选。参与匹配的候选必须属于目标文档和修订，格式及点或范围类型也要一致。

| 返回值 | 含义与操作 |
| --- | --- |
| `Exact` | 同一文档、相同稳定修订且原锚匹配，直接定位。 |
| `Relocated` | 上下文唯一匹配到一个锚，用新位置恢复。 |
| `Ambiguous` | 上下文对应多个不同锚，保留原记录，等待消歧。 |
| `Missing` | 找不到可靠匹配，保留原记录。临时修订即使同名也不足以精确恢复。 |

恢复到匹配的锚点后，用新视图的 `go_to(index)` 导航到对应位置。按[帧提交协议](navigation.md#快速翻页)接收新画面，显示确认前保留原进度。
