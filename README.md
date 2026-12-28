# ABCDE

OpenHarmony 方舟字节码（ABC / HAP）解析、反汇编与源码恢复工具。

> **项目状态（2026-12-28 起）**：当前仓库**只维护 Rust 技术栈**（`rust/` 核心库与 CLI/本地服务，以及 `web/` Web 前端）。
> 原 Kotlin Multiplatform / Compose 桌面端与 Kotlin 反编译器已**归档，不再维护**。

## 当前架构

| 目录 / Crate | 说明 |
|---|---|
| `rust/core`（`abcde-core`） | ABC 容器与元数据解析、ISA 指令解码、字节码控制流/协议证明与源码恢复、自有 typed source IR、IR 数据流与调用来源分析（`analysis`）。源码经 Oxc AST 直接构造并重新 parse/semantic 校验。 |
| `rust/cli`（`abcde-cli`，二进制 `abcde`） | 命令行工具：反汇编、模块/方法反编译（支持 `--view full/simplified`）、IR 与分析导出（`method-ir` / `module-ir` / `context-ir`）、批量模块恢复扫描。 |
| `rust/server-app`（`abcdecoder-server`，二进制 `abcdecoder`） | 本地 HTTP 服务与宿主边界（独立 worker 线程执行任务），编译期内嵌 `web/dist`。 |
| `web/` | Vue 3 + Monaco 前端，提供模块/方法源码双视图切换、反汇编跳转、导入调用来源与资源/结构浏览。 |

详细使用、恢复范围与验证边界见：
- [Rust 核心与 CLI 文档](rust/README.md)
- [Web 前端与端到端验证文档](web/README.md)

## 快速开始

Rust server 在编译时通过 `rust-embed` 内嵌 `web/dist`（`web/dist` 被 git 忽略、不随仓库提交），因此**首次构建或干净克隆后必须先构建前端**，再编译 Rust：

```sh
# 1. 前端依赖与构建（packageManager 见 web/package.json）
pnpm --dir web install --frozen-lockfile
pnpm --dir web build

# 2. Rust 静态检查与测试（CI 见 .github/workflows/rust-web.yml）
cargo fmt --manifest-path rust/Cargo.toml --all --check
cargo clippy --locked --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --locked --manifest-path rust/Cargo.toml --workspace

# 3. 构建并启动本地服务（默认监听 http://127.0.0.1:16566）
cargo build --release --locked --manifest-path rust/Cargo.toml --workspace --bins
./rust/target/release/abcdecoder
```

常用 CLI 示例（在仓库根目录执行，使用内置公开 fixture）：

```sh
# 恢复单个模块为 ArkTS 源码，并切换完整 / 简化视图
cargo run --release --locked --manifest-path rust/Cargo.toml -p abcde-cli -- \
  module rust/core/tests/fixtures/sendable/fieldless-o2.abc \
  --record '&shared&1' --format arkts --view simplified --out /tmp/module.ts

# 导出模块 IR 及数据流 / 调用来源分析 JSON
cargo run --release --locked --manifest-path rust/Cargo.toml -p abcde-cli -- \
  module-ir rust/core/tests/fixtures/array-flow/o2.abc \
  --record '&arrayflow&1' --out /tmp/module.ir.json
```

## ISA 指令表

Rust 解码器与 Web 元数据浏览共用内嵌快照 `rust/core/resources/isa-24.json`（版本 `24.0.0.0`，通过 `include_str!` 编译进二进制，不依赖任何外部语言目录）。

ISA schema 的独立生成与校验脚本已迁移到 Rust 侧：`rust/tools/update_isa.py`（依赖 Python 3 与 PyYAML）。升级指令表时请固定上游 `arkcompiler_runtime_core` 的具体 commit 或校验 SHA-256，并用 `--check` 做离线一致性检查，不要直接拉取浮动 `master` 覆写：

```sh
# 离线校验当前内置快照的 schema 合法性与规范格式（CI 友好）
python3 -B rust/tools/update_isa.py --check

# 从固定版本的本地 isa.yaml 生成 / 更新
python3 -B rust/tools/update_isa.py --input /path/to/isa.yaml
```

## 历史 Kotlin 归档说明

Kotlin 归档信息（仅供查阅历史实现，不参与当前构建）：

- **tag `archive/kotlin-final`**：移除 Kotlin 工程前的最后一个完整提交，包含原 Gradle 构建、Compose 桌面端（`abcdecoder/`）、Kotlin 解析库与反编译器（`modules/`）以及 Kotlin 示例（`examples/`）。
- **分支 `archive/kotlin-wip`**：归档前本地未提交 Kotlin 改动（旧 v1 反编译清理、v2 async 字符串恢复原型、`isa.json` 24.0.0.0 本地副本等）的留档，不含任何后续维护承诺。
- `docs/` 下保留的历史设计文档与验证报告反映其各自日期时的架构状态；阅读时以 `rust/README.md` 的现行契约说明为准。
- 原 Compose 工程使用的界面 SVG 图标与 JetBrains Mono 字体已静态保存在 `web/public/` 下，Web 构建运行不依赖原 Kotlin 目录。
