# Hebi

跨平台阅读器核心库。当前为 Rust 2024 单 crate，处于 M0 原型阶段。

## 本地开发

安装 rustup 和宿主链接器。Windows 使用 MSVC 工具链。仓库的
[`rust-toolchain.toml`](rust-toolchain.toml) 固定 Rust 1.100.1、rustfmt、
Clippy 和 `wasm32-unknown-unknown` 标准库。

CI 使用 Rust 1.100.1 自带的 Cargo 1.100.1。本地也可以使用 huacnlee/cargo。
若本地默认使用第三方 Cargo，可将下方命令中的 `cargo` 替换为
`rustup run 1.100.1 cargo`，用与 CI 一致的版本复现检查。

## 复现 CI

在仓库根目录依次执行以下命令，任一步失败都需修复后重跑。

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked
cargo build --locked --lib --target wasm32-unknown-unknown
```

[GitHub Actions](.github/workflows/ci.yml) 在 Windows 和 Linux 上分别执行以上检查。
单元测试运行在宿主平台。WASM 检查只交叉编译库，浏览器运行验证由 PS-213 覆盖。
