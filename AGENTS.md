# 仓库语言约定

- 源码中的注释使用英文，包括 Rust 的文档注释（`///` 和 `//!`）。
- 项目文档使用中文，包括 `README.md` 和 `docs/` 下的文档。

## LayerFS

- 项目为 `hebi/hebi`，使用 Docker 上的 SQLite Store `hebi` 和沙箱 `work`（`rust:1-bookworm`）。Rust 版本以 `rust-toolchain.toml` 为准。
- 共用沙箱内的 Cargo 依赖缓存，每次挂载独立构建。依赖缓存、`target/`、外部样书和测试输出均不提交。
- 本机 12 核、15.5 GiB 内存，并行开发时每次构建最多用 3 个作业。升级、删除和压缩由用户决定。
