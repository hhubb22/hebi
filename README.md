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

## 多视图与墨水屏联合验证

用 `cargo test --locked --test presentation` 运行[软件面板测试](tests/presentation.rs)。
同一物理页上的不同锚点可以对应相同的像素。切换物理页、方向或缩放时，宿主应更新
`Panel::queue` 的页面代次，强制全刷。

- 每个面板只保留一笔在途提交。用设备回执调用 `Panel::confirm`，只有返回帧编号时
  才交给 `View::confirm`。若面板实际显示了已过时的帧，保留原阅读进度并调用
  `suspend_hits`，直到新目标确认。重复或无关的回执直接忽略。
- `NoUpdate` 表示面板已显示相同像素。仍须确认对应的视图帧，以便切换命中几何和阅读位置。
- 在途刷新超时后暂停命中。宿主排空或重置设备后再调用 `resynchronized`，
  等全刷确认后恢复命中。测试仅模拟软件像素与确认时序，未测量真机波形、残影或功耗。
