# ABCDE Rust 核心与命令行工具

`abcde` 是 OpenHarmony 方舟字节码（ABC / HAP）的命令行解析、反汇编与源码恢复工具，基于 `rust/core` 中的核心库 `abcde-core` 构建。

## 构建与运行环境

- 需要 Rust stable 工具链，依赖版本由 `Cargo.lock` 锁定。
- 输入支持独立 `.abc` 文件和 `.hap` 应用包。支持的 ABC 字节码版本为 `12.0.6.0`、`13.0.1.0` 和 `24.0.0.0`；不在白名单中的版本会被明确拒绝，不会按其他版本硬猜解析。

```sh
cargo build --release --manifest-path rust/Cargo.toml -p abcde-cli
./rust/target/release/abcde --version
./rust/target/release/abcde <子命令> --help
```

## 输入与条目选择

- 独立 `.abc` 文件可直接传入位置参数 `<INPUT>`。
- `.hap` 本质是包含签名块的 ZIP 归档；若包内只有一个 ABC 条目，可直接解析；包含多个 ABC 条目（如主包 `ets/modules.abc` 与其他 HAP/HSP 条目）时，用 `--entry <条目路径>` 指定目标。
- CLI 专注于字节码与模块恢复；HAP 的离线验签（包完整性、CMS 签名与证书链、Profile 一致性）由网页工作台「签名信息」页和 `abcdecoder` SDK 的 `getHap().verification` 提供。

## 子命令一览

| 子命令 | 说明 |
|---|---|
| `inspect` | 列出方法元数据（偏移、名称、所属类/record、参数数、虚拟寄存器数、代码字节数、异常表项数等） |
| `disasm` | 将单个方法反汇编为 JSON 指令序列（含助记符、操作数、偏移与指令宽度） |
| `decompile` | 将单个方法恢复为 JavaScript 或 ArkTS 代码片段 |
| `module` | 按精确 `--record` 名称恢复完整模块源码（包含模块初始化与导入导出结构） |
| `method-ir` | 导出单个方法的源码 IR、CFG、def-use 与调用来源分析（不生成源码文本） |
| `module-ir` | 导出指定模块的模块 IR 与数据流/调用分析 JSON |
| `scan` | 扫描所有 ABC 条目中的全部方法，将恢复统计和源码写入新报告目录 |
| `scan-modules` | 按模块 record 扫描模块恢复，统计成功/失败分类并将源码写入新报告目录 |
| `index-contexts` | 不依赖方法源码能否完整生成，独立建立跨 ABC 的函数/闭包上下文索引 |
| `context-ir` | 指定 `--context`（来自 `contexts.jsonl`）恢复带显式外部绑定的上下文 IR |

### 通用参数约定

- `--method <OFFSET>`：方法 record 的偏移，接受十进制（如 `272`）或 `0x` 前缀十六进制（如 `0x110`）。先用 `inspect` 查询偏移最稳妥。
- `--view full|simplified`：源码视图，默认 `full`。`full` 侧重保留控制流与语义对应关系；`simplified` 在此基础上做进一步可读化简化。模块在完整视图无法通过完整恢复证明时，会报告诊断而非输出不可靠代码。
- `--format`：
  - 方法（`decompile`）：`esm`（默认，`.js` 语法片段）或 `arkts`（支持 `import lazy` 等 ArkTS 特有语法，输出 `.ts`）。
  - 模块（`module` / `scan-modules`）：`esm`（默认，`.mjs`）、`arkts`（`.ts`）或 `commonjs`（CommonJS loader 形式，`.cjs`）。
- `--ir <FILE>`：在 `decompile` 或 `module` 额外写出简化前的 IR / CFG sidecar JSON（注意 IR 始终对应简化前的恢复结果）。
- `--out <路径>`：输出文件或报告目录路径。为保护已有文件，若目标文件或报告目录已存在，命令会报错退出而不覆盖。
- 不带 `--out` 的 `decompile`、`module` 直接将源码输出到标准输出，适合管道处理。

## 常用示例

以下示例均可在仓库根目录使用自带的公开测试样例直接运行（输出文件名如已存在请换一个或先删除）：

```sh
# 1. 查看方法列表（--filter 按方法名或类名子串过滤）
./rust/target/release/abcde inspect rust/core/tests/fixtures/array-flow/o2.abc --limit 10
./rust/target/release/abcde inspect app.hap --entry ets/modules.abc --filter EntryAbility --limit 20

# 2. 反汇编指定方法为 JSON
./rust/target/release/abcde disasm rust/core/tests/fixtures/array-flow/o2.abc --method 0x110

# 3. 单方法反编译（标准输出，切换简化视图）
./rust/target/release/abcde decompile rust/core/tests/fixtures/array-flow/o2.abc --method 0x110 --view simplified
./rust/target/release/abcde decompile app.hap --entry ets/modules.abc --method 0x1a20 --format arkts --out method.ts

# 4. 完整模块恢复（Sendable / lazy 等结构需要整模块上下文才能完整恢复）
./rust/target/release/abcde module rust/core/tests/fixtures/sendable/fieldless-o2.abc \
  --record '&shared&1' --format arkts --view simplified --out module.ts

# 5. 导出 IR 与调用来源分析
./rust/target/release/abcde method-ir rust/core/tests/fixtures/array-flow/o2.abc --method 0x110 --out method-ir.json
./rust/target/release/abcde module-ir rust/core/tests/fixtures/array-flow/o2.abc --record '&arrayflow&1' --out module-ir.json

# 6. 批量恢复扫描与上下文索引（输出目录需为尚不存在的新目录）
./rust/target/release/abcde scan-modules app.hap --out out/modules --format esm
./rust/target/release/abcde scan app.hap --out out/methods --limit 1000
./rust/target/release/abcde index-contexts app.hap --out out/contexts
./rust/target/release/abcde context-ir app.hap --context <contexts.jsonl 中的 ID> --out out/context-ir.json
```

`scan` 和 `scan-modules` 默认每个 ABC 写出前 20 个成功样本的源码；加 `--emit-all` 可写出全部成功恢复的样本，`--limit <N>` 可限制每个 ABC 扫描的方法或 record 数。

## 源码恢复与模块边界

- **方法与模块的区别**：`decompile` 只恢复一个方法的函数体片段，适合快速查看逻辑；当方法依赖外部闭包绑定、模块级 `lazy` 语义、`import lazy` 或 Sendable 类定义协议时，单方法片段可能无法完整表达上下文，此时推荐使用 `module` 按 record 恢复整个模块。
- **恢复证明原则**：引擎在能够静态证明控制流、绑定捕获、异常出口和模块加载协议安全时才生成结构化源码；无法证明的位置会保留诊断信息或明确报错，而不是生成语义错误的猜测代码。模块级恢复结果会经过 AST 解析与语义校验。
- **格式说明**：模块输出 `esm` 与 `arkts` 面向标准模块语法；部分 Ark 专有运行时调用（如 `import lazy` 的执行时语义）需要在 Ark 运行时环境下加载，Node 可直接执行纯 ESM 子集。
- **恢复诊断**：无法恢复的原因按结构化错误类别返回（例如不支持的闭包捕获形态、动态导入说明符未证明为字符串、模块惰性加载请求等），便于在批量扫描报告中统计失败分布。

## 工作区 Crate 结构

| 路径 | Crate / 目标 | 职责 |
|---|---|---|
| `rust/core` | `abcde-core`（lib 名 `abcde`） | ABC / HAP / `resources.index` 解析、反汇编、CFG/IR/数据流分析、源码恢复与 Oxc AST 输出、离线验签 |
| `rust/cli` | `abcde-cli`（bin `abcde`） | 命令行参数解析、文件输入与报告输出 |
| `rust/session` | `abcde-session` | 会话缓存、模块/方法/搜索/资源查询与 JSON 接口，供 CLI/WASM 等宿主复用 |
| `rust/wasm-app` | `abcde-wasm`（`cdylib`） | 编译为 `wasm32-unknown-unknown` 的 C ABI 导出层，不含 WASI 系统依赖 |

## 开发与测试

```sh
cargo fmt --manifest-path rust/Cargo.toml --all --check
cargo clippy --locked --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --locked --manifest-path rust/Cargo.toml --workspace
```

测试使用的样例位于 `rust/core/tests/fixtures/` 和 `rust/cli/tests/fixtures/`，均为公开或手写的合成字节码样例，可在本地用 DevEco Studio 的 `es2abc`（API 18 对应 ABC 13.0.1.0）复现编译。

### ISA 指令表更新

解码器使用的 ISA 快照保存在 `rust/core/resources/isa-24.json`（版本 `24.0.0.0`），通过编译期内嵌加载。维护脚本为 `rust/tools/update_isa.py`（需要 Python 3 与 PyYAML）：

```sh
# 离线校验内置快照的 schema 与格式（无需联网）
python3 -B rust/tools/update_isa.py --check

# 用上游固定 commit 的本地 isa.yaml 生成更新快照
python3 -B rust/tools/update_isa.py --input /path/to/isa.yaml
```

更新 ISA 快照时建议固定上游 `openharmony/arkcompiler_runtime_core` 的具体 commit 或记录输入文件 SHA-256，不要用浮动分支覆盖。

## License

[Apache-2.0](../LICENSE)
