# ABCDE

OpenHarmony 方舟字节码（ABC / HAP）解析、反汇编与源码恢复工具。

> **项目状态**：当前仓库维护 Rust 核心与 CLI、`abcdecoder` TypeScript/WASM SDK（`packages/abcdecoder`），以及依赖该 SDK 的纯前端 Web 工作台（`web/`）。
> 原 Kotlin Multiplatform / Compose 桌面端与 Kotlin 反编译器已**归档，不再维护**；本地 Rust HTTP 服务（`serve`）也已移除，前端与 Rust 原生 CLI 完全解耦。

## 当前架构

| 目录 / Crate | 说明 |
|---|---|
| `rust/core`（`abcde-core`，lib `abcde`） | ABC 容器与元数据解析、ISA 指令解码、字节码控制流/协议证明与源码恢复、自有 typed source IR、IR 数据流与调用来源分析（`analysis`）。源码经 Oxc AST 直接构造并重新 parse/semantic 校验。 |
| `rust/cli`（`abcde-cli`，二进制 `abcde`） | 纯命令行工具（`clap` derive 参数）：反汇编、模块/方法反编译（支持 `--view full/simplified`）、IR 与分析导出（`method-ir` / `module-ir` / `context-ir`）、批量模块恢复扫描（`scan` / `scan-modules`）、上下文索引（`index-contexts` / `context-ir`）。**不含 HTTP 服务，编译不依赖 `web/dist`**。 |
| `rust/session`（`abcde-session`） | 宿主无关的会话缓存与查询/资源/搜索/媒体 JSON 操作，供 WASM 桥使用。 |
| `rust/wasm-app`（`abcde-wasm`） | WASM `cdylib` C ABI 桥：内存 HAP/ABC/资源索引会话、JSON envelope 调用、`wasm_media` 原始媒体字节直出（免 base64）与 `env.abcde_progress` 进度回调，**不依赖 WASI**。 |
| `packages/abcdecoder`（npm 包 `abcdecoder`） | 同构 TypeScript/WASM SDK。只导出核心接口 **`Abcdecoder`**（WASM 解析与查询本身 + JS/TS 层包装）和 `createAbcdecoder` 工厂，不含文件选择/路径打开等平台能力。Node 下跑在 `worker_threads`，浏览器下经 `"browser"` 条件导出跑在 Web Worker；支持双格式（ESM/CJS）与自包含 `.d.ts`/`.d.cts`。 |
| `web/` | Vue 3 + Monaco 纯前端 WASM 项目（唯一构建 `web/dist`）。通过 `link:../packages/abcdecoder` 依赖 `abcdecoder` 库；启动时在页面模块执行前把核心实例挂到 **`window._abcde`**，平台能力（`<input type="file">` 选文件、Blob URL 预览）放在独立平台模块中，不挂在 `window._abcde` 上。 |

前端 HAP 工作台同时提供：Config JSON 的 Monaco 语法高亮与左右面板分隔条拖动调宽，以及「签名信息」页的 **HAP 包完整性 + CMS 签名 + X.509 证书链 + Profile 离线密码学验签与绑定一致性**（核心逻辑在 `rust/core/src/hap/verify.rs`，纯 Rust 实现，同时运行于浏览器 WASM 与 Node Worker WASM；离线信任边界在页面中如实标注）。

详细使用与验证边界见：
- [Rust 核心与 CLI 文档](rust/README.md)
- [`abcdecoder` npm 包文档](packages/abcdecoder/README.md)
- [Web 前端与端到端验证文档](web/README.md)

## 能力边界设计（参考 proxy-crab-t 的结构思想）

- **核心 `Abcdecoder` 接口（与平台无关）**：`openSession(bytes, options?)`（把内存字节解析为会话）+ `listSessions` / `closeSession` + `getHap`（从会话构建 HAP 数据模型）/ `listEntries` / `getAbc` / `listModules` / `getModule` / `getModuleCalls` / `listMethods` / `getMethod` / `search` / `getChecksum` / `listResources` / `getResourceMatrix` / `getResource` / `getMedia` + `dispose()`。所有方法统一接受 `CallOptions`（`signal`、`onProgress(state, progress)`），错误统一为 `AbcdecoderError { code, message }`。
- **平台能力（在平台层独立表达，不进核心接口也不挂 `window._abcde`）**：浏览器文件选择打开（`web/src/platform` 读取 `File` 字节后调用核心 `openSession`）、把媒体转为 `<img>` 可用的 URL（小图解码 base64 转 Blob URL，大媒体直接透传核心返回的 Blob URL）。
- **媒体输出由 `blobUrl` 参数控制**：`getMedia({ session, entry, blobUrl })` 返回 `MediaResult` 判别联合。`blobUrl` 省略或为 `false` 时返回 `{ mime, encoding: "base64", base64 }`；传 `blobUrl: true` 时，Rust 跳过 base64，Worker 从 WASM 线性内存直接取出原始字节并用 `ArrayBuffer` **零拷贝 transfer** 回主线程生成 **Blob URL**（`{ mime, encoding: "blob", url }`），完全不走 Rust base64 编码、跨线程大字符串序列化或主线程 `atob` 解码。前端预览平台层显式传 `blobUrl: true`，因此所有图片预览都免 base64。

## 快速开始

### Rust CLI（纯命令行，无需前端）

构建 `abcde` 不需要 Node、不需要先构建前端：

```sh
# 静态检查与测试（CI 见 .github/workflows/rust-web.yml）
cargo fmt --manifest-path rust/Cargo.toml --all --check
cargo clippy --locked --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --locked --manifest-path rust/Cargo.toml --workspace

# 构建纯 CLI
cargo build --release --locked --manifest-path rust/Cargo.toml -p abcde-cli
./rust/target/release/abcde --help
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

### `abcdecoder` npm SDK

```sh
pnpm --dir packages/abcdecoder install --frozen-lockfile
pnpm --dir packages/abcdecoder build
# 完整测试：npm pack → 干净临时目录离线 npm install → ESM/CJS 运行、取消恢复、大媒体 Blob URL、d.ts 类型检查
pnpm --dir packages/abcdecoder test
```

Node.js 中使用（ESM / CJS 均可）：

```js
import { readFileSync } from "node:fs";
import { createAbcdecoder } from "abcdecoder";

const abc = await createAbcdecoder();
const session = await abc.openSession(readFileSync("app.hap"), { name: "app.hap" });
const hap = await abc.getHap({ session: session.id });
await abc.closeSession(session.id);
await abc.dispose(); // 释放内部 Worker（空闲时 Worker 已自动 unref，不写也不阻塞进程退出）
```

### 纯前端 WASM 网页（依赖 `abcdecoder` 库，纯 Vite 管理，无后端依赖）

前端脚本由 Vite 统一管理（`web/package.json` 里 `"dev": "vite"`、`"build": "vite build"`、`"preview": "vite preview"`、`"typecheck": "vue-tsc --noEmit"`）。链接的本地 `abcdecoder` 包构建由 `web/vite.config.ts` 里的 `ensureAbcdecoderBuilt` 插件在 `buildStart` 钩子自动执行一次，因此**即使干净克隆没有 `packages/abcdecoder/dist`，直接跑 `pnpm dev` / `pnpm build` 也能工作**。仓库根目录提供了转发 `package.json`，在根目录或 `web/` 子目录执行 `pnpm dev` 都可以：

```sh
# 首次 / 干净克隆：先安装 SDK 子包与 web 各自的依赖（web 用 link:../packages/abcdecoder 链接 SDK）
pnpm --dir packages/abcdecoder install --frozen-lockfile
pnpm --dir web install --frozen-lockfile

# 开发模式（在仓库根目录或 web/ 目录执行均可，脚本就是纯 `vite`）
pnpm dev

# 生产构建 web/dist（在根目录或 web/ 目录执行均可，脚本就是纯 `vite build`）
pnpm build
# 如需单独跑 vue-tsc 类型检查（vue-tsc 需先存在 SDK 的 .d.ts，上面 build 已生成）：
pnpm typecheck

# 本地预览构建产物
pnpm preview

# 用任意静态 HTTP 服务托管产物即可，无需任何后端服务：
python3 -m http.server 8080 --directory web/dist
```

- `web/dist` 包含 `index.html`、JS/CSS/字体/图标、Web Worker chunk 和 `.wasm`（约 4.8 MB 原始、gzip 后约 1.3 MB）；`base` 为 `./`，可直接部署到任意静态子路径（如 GitHub Pages）。
- 浏览器通过文件选择框读取本机 HAP / ABC / `resources.index`；图片预览平台层统一传 `blobUrl: true` 使用核心返回的 Blob URL，免 base64 解码。全程不请求 `/api`，文件不上传。
- 请通过 HTTP(S) 静态服务访问，**不要直接双击 `file://` 打开**（浏览器会拦截 ES Module、Worker 和 WASM 加载）。严格 CSP 下需允许 `'wasm-unsafe-eval'` 与 `worker-src 'self'`（或 blob worker）。
- 取消正在运行的重计算会终止并重建 Worker，随后自动从主线程保留的原始字节恢复已打开的会话（保持原会话 ID），其它已排队任务不受影响。
- 端到端验证（真实 Chromium + 纯静态服务器，断言零 `/api` 请求并与 release CLI 源码对比）：

```sh
pnpm --dir packages/abcdecoder install --frozen-lockfile
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo build --release --locked --manifest-path rust/Cargo.toml -p abcde-cli
python3 -B web/scripts/check_wasm_frontend.py --dir web/dist
```

## ISA 指令表

Rust 解码器与 Web 元数据浏览共用内嵌快照 `rust/core/resources/isa-24.json`（版本 `24.0.0.0`，通过 `include_str!` 编译进二进制，不依赖任何外部语言目录）。

ISA schema 的独立生成与校验脚本位于 `rust/tools/update_isa.py`（依赖 Python 3 与 PyYAML）。升级指令表时请固定上游 `arkcompiler_runtime_core` 的具体 commit 或校验 SHA-256，并用 `--check` 做离线一致性检查，不要直接拉取浮动 `master` 覆写：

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
