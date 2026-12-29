# ABCDE

OpenHarmony 方舟字节码（ABC / HAP）解析、反汇编与源码恢复工具包。

ABCDE 将方舟字节码解析、反汇编、控制流与数据流分析、模块级源码恢复集成在同一套引擎中，提供三种使用方式：**命令行工具 `abcde`**、**TypeScript / WebAssembly SDK（`abcdecoder`）**，以及**纯前端网页工作台**。

## 主要功能

- **多格式输入**：读取 `.abc` 字节码文件、`.hap` 应用包（含多 ABC 条目与资源文件）以及独立的 `resources.index` 资源索引。支持的 ABC 版本为 `12.0.6.0`、`13.0.1.0` 和 `24.0.0.0`。
- **反汇编与方法级恢复**：按方法偏移导出解码后的指令，或将单个方法恢复为 JavaScript / ArkTS 代码；支持完整视图与简化视图。
- **模块级源码恢复**：按模块 record 恢复完整模块源码（保留模块加载器与 import/export 结构），可输出 ESM（`.mjs`）、ArkTS（`.ts`）或 CommonJS 代码，并报告未能完整恢复模块的具体诊断。
- **IR 与数据流分析**：导出方法或模块的源码 IR、控制流图、def-use 与调用来源信息；支持批量扫描整个包的恢复情况，或建立跨函数上下文索引。
- **HAP 离线验签**：在网页工作台「签名信息」页和 SDK 的 `getHap().verification` 中提供包完整性摘要、CMS 签名（RSA PKCS#1 / RSA-PSS、ECDSA P-256 / P-384）、X.509 证书链与 Profile（`.p7b`）的离线验签及一致性检查。验签结果只反映包是否被篡改、签名与证书链在密码学上是否有效、Profile 是否与包名和签名证书匹配；不包含设备系统信任库锚定、CRL/OCSP 吊销查询、上架票据策略或 fs-verity 代码页签名，不等同于设备安装时的系统信任判定。
- **本地隐私处理**：网页工作台基于浏览器 Web Worker 中的 WebAssembly 运行，所有解析、反编译和验签均在本地完成，文件不会上传到服务器。

## 使用方式一：命令行工具 `abcde`

构建需要 Rust 工具链（stable）：

```sh
cargo build --release --manifest-path rust/Cargo.toml -p abcde-cli
./rust/target/release/abcde --help
```

常用子命令：

| 子命令 | 作用 |
|---|---|
| `inspect` | 列出方法元数据（偏移、名称、所属 record、寄存器与代码大小），支持 `--filter` 筛选与 `--limit` 限制条数 |
| `disasm` | 反汇编指定方法为指令 JSON（`--method` 支持十进制或 `0x` 十六进制偏移） |
| `decompile` | 恢复单个方法为 JS / ArkTS 片段（`--view full/simplified`、`--format esm/arkts`） |
| `module` | 按 `--record` 精确恢复完整模块源码（`--format esm/arkts/commonjs`、`--view full/simplified`） |
| `method-ir` / `module-ir` | 导出方法或模块的 IR、控制流与数据流分析 JSON |
| `scan` / `scan-modules` | 批量扫描整个输入文件的方法 / 模块恢复结果并生成报告目录 |
| `index-contexts` / `context-ir` | 建立跨 ABC 上下文索引，并按上下文 ID 导出上下文 IR |

输入为 `.abc` 时直接读取；输入为 `.hap` 且包含多个 ABC 条目时，通过 `--entry <条目路径>` 指定目标条目。指定 `--out` / `--ir` 输出文件或报告目录时，若目标已存在程序会拒绝覆盖。

使用示例（在仓库根目录执行，使用仓库自带的测试样例）：

```sh
CLI="./rust/target/release/abcde"

# 列出方法信息
$CLI inspect rust/core/tests/fixtures/array-flow/o2.abc --limit 10

# 恢复单个方法（输出到终端）
$CLI decompile rust/core/tests/fixtures/array-flow/o2.abc --method 0x110 --view simplified

# 恢复完整模块为 ArkTS 并写入文件（再次运行前请先删除旧的 module.ts）
$CLI module rust/core/tests/fixtures/sendable/fieldless-o2.abc \
  --record '&shared&1' --format arkts --view simplified --out module.ts

# 导出模块 IR 与数据流分析
$CLI module-ir rust/core/tests/fixtures/array-flow/o2.abc \
  --record '&arrayflow&1' --out module-ir.json

# 批量扫描模块恢复并输出报告目录（scan-modules-out 需为新目录）
$CLI scan-modules rust/core/tests/fixtures/array-flow/o2.abc --out scan-modules-out
```

更完整的参数说明见 [Rust CLI 文档](rust/README.md)。

## 使用方式二：网页工作台

网页工作台（`web/`）基于 Vue 3、Monaco 与 WebAssembly，可在浏览器中打开 HAP、ABC 或 `resources.index` 文件：

- 浏览包内文件树、模块与类结构，查看模块完整 / 简化源码与恢复诊断，查看方法反汇编与调试信息；
- 方法名与字符串搜索、资源索引矩阵与图片预览；
- `module.json` 语法高亮与面板宽度调节；
- HAP「签名信息」页展示离线验签结论、完整性摘要、证书链与 Profile 一致性详情。

本地运行与构建（需要 Node.js `^20.19.0` 或 `>=22.12.0`、pnpm，以及带 `wasm32-unknown-unknown` target 的 Rust 工具链）：

```sh
pnpm --dir packages/abcdecoder install --frozen-lockfile
pnpm --dir web install --frozen-lockfile

# 开发模式（在仓库根目录执行即可）
pnpm dev

# 生产构建，产物输出到 web/dist（首次构建会自动编译并打包本地 abcdecoder SDK 与 WASM）
pnpm build

# 本地预览构建产物
pnpm preview
```

`web/dist` 是静态资源目录，可以部署到任意静态文件服务器或 GitHub Pages 等静态托管平台（构建使用相对路径 `./`）。请通过 HTTP(S) 访问页面，不要直接用 `file://` 打开；若站点配置了严格 Content-Security-Policy，需要允许 `'wasm-unsafe-eval'` 与 Web Worker。

部署与验证说明见 [网页工作台文档](web/README.md)。

## 使用方式三：TypeScript / WASM SDK

`packages/abcdecoder` 提供与平台无关的解析查询接口 `Abcdecoder` 和工厂函数 `createAbcdecoder()`：在 Node.js（>= 20）中运行于 `worker_threads`，在浏览器打包工具（Vite、Webpack 等）中自动通过 `browser` 入口运行于 Web Worker，支持 ESM 与 CommonJS 导入及完整 TypeScript 类型。

SDK 当前以源码形式提供（尚未发布到公共 npm registry），可以在本地构建后使用：

```sh
pnpm --dir packages/abcdecoder install --frozen-lockfile
pnpm --dir packages/abcdecoder build   # 输出 dist/ 与 abcdecoder.wasm
```

在你的项目中可以通过相对路径依赖本地包（例如 `"abcdecoder": "file:../abcde/packages/abcdecoder"` 或 `link:../packages/abcdecoder`）。Node.js 中的基本用法：

```js
import { readFileSync } from "node:fs";
import { createAbcdecoder } from "abcdecoder";

const abc = await createAbcdecoder();
const session = await abc.openSession(readFileSync("./app.hap"), { name: "app.hap" });

const hap = await abc.getHap({ session: session.id });
const modules = await abc.listModules({ session: session.id });
console.log(hap.verification.status, modules.items.length);

await abc.closeSession(session.id);
await abc.dispose();
```

全部接口参数、取消与进度回调、媒体输出和错误码说明见 [`abcdecoder` SDK 文档](packages/abcdecoder/README.md)。

## 仓库结构

| 目录 | 说明 |
|---|---|
| `rust/core` | ABC / HAP / `resources.index` 解析、ISA 解码、源码恢复引擎、分析与离线验签核心库（Rust crate `abcde-core`） |
| `rust/cli` | 命令行工具 `abcde`（crate `abcde-cli`） |
| `rust/session` | 会话、查询与资源操作的共享实现（crate `abcde-session`） |
| `rust/wasm-app` | 将引擎编译为 WebAssembly 模块的桥接层（crate `abcde-wasm`） |
| `packages/abcdecoder` | TypeScript / WASM SDK `abcdecoder` |
| `web/` | 纯前端网页工作台（Vue 3 + Vite） |

## 历史 Kotlin 版本

早期基于 Kotlin Multiplatform / Compose 的桌面版本与 Kotlin 解析库保留在 `archive/kotlin-wip` 分支中供历史参考，不再随主线维护。当前主线由 Rust 核心库、CLI、WASM SDK 与网页工作台组成。

## 开发检查

```sh
# Rust 格式化、静态检查与测试
cargo fmt --manifest-path rust/Cargo.toml --all --check
cargo clippy --locked --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --locked --manifest-path rust/Cargo.toml --workspace

# SDK 类型检查与打包安装测试
pnpm --dir packages/abcdecoder typecheck
pnpm --dir packages/abcdecoder test

# 网页工作台类型检查与前端验证
pnpm build
pnpm typecheck
node web/scripts/check_client.mjs
```

## License

[Apache-2.0](LICENSE)
