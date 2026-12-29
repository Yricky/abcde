# ABCDecoder 网页工作台

Vue 3 / TypeScript / Vite / Monaco **纯前端 WASM 项目**：只依赖 `abcdecoder` TypeScript/WASM 包（位于 `../packages/abcdecoder`），解析与反编译在浏览器 Web Worker 中本地完成。**没有任何后端依赖、不请求 `/api`**，与 Rust 原生 CLI 完全分离（CI 只把 release CLI 当作源码比对基准，前端运行不需要它）。

## 架构分层（参考 proxy-crab-t 的 backend 抽象思路）

- **核心 `Abcdecoder` 实例 → `window._abcde`**：
  - 接口 `Abcdecoder` 由 `abcdecoder` 包导出（纯解析与数据模型能力：`openSession`、`listSessions`、`closeSession`、`getHap`、`listEntries`、`getAbc`、`listModules`、`getModule`、`getModuleCalls`、`listMethods`、`getMethod`、`search`、`getChecksum`、`listResources`、`getResourceMatrix`、`getResource`、`getMedia` 与 `dispose`）。
  - 启动入口 `src/main.ts` 在**任何 `App.vue` 模块代码执行之前**通过顶层 `await createAbcdecoder()`（来自 `abcdecoder` 包）初始化 WASM Worker，再调用 `installAbcdecoder` 用 `Object.defineProperty(window, "_abcde", { value, writable: false, configurable: false })` 挂到 `window._abcde`，最后才 `await import("./App.vue")` 并挂载 Vue。
  - 若宿主页面在我们的 bundle 执行前已预置 `window._abcde`（例如外部自定义 provider 或测试 mock），bootstrap 直接**复用该外部实例**，不覆盖。
  - 组件与 `useTask` 通过 `src/api/runtime.ts` 的 `useAbcdecoder()` / `getAbcdecoder()` 获取该实例。
- **平台能力独立在 `src/platform/`（不挂在 `window._abcde` 上）**：
  - `platform.openFile(file: File, options?)`：宿主文件选择交互拿到 `File` 后读取字节，再调用核心 `_abcde.openSession(bytes, { name: file.name })`。UI 弹窗使用浏览器 `<input type="file" aria-label="本地文件">`。
  - `platform.mediaUrl(session, entry)`：调用核心 `_abcde.getMedia({ session, entry, blobUrl: true })`——显式通过 `blobUrl: true` 参数要求返回 `{ encoding: "blob", url }`（Blob URL），平台层直接缓存该 URL 并在会话关闭时 `URL.revokeObjectURL` 回收，全程零 base64 解码（SDK 用户若省略 `blobUrl` 或传 `false` 则拿到 `base64` 形式）。
- **任务封装 `src/api/useTask.ts`**：`createTask` / `useTask` 直接按 `Abcdecoder` 上的具名方法名（如 `getModule`、`listModules`、`getMethod`）调用 `window._abcde` 上的对应方法，完整保留 `AbortSignal` 取消、迟到结果抑制、进度回调、`source_changed` 标记和 `AbcdecoderError` 错误规范化。接口与 DTO 类型统一从 `abcdecoder` 包导入（`src/api/types.ts` 只做类型 re-export）。

## 运行

环境：Node `^20.19.0 || >=22.12.0`（本机 Node 26 已验证）与 pnpm（`packageManager` 指定为 `pnpm@12.29.0`），以及带 `wasm32-unknown-unknown` target 的 Rust 工具链（`abcdecoder` 包构建时会执行 `cargo build -p abcde-wasm --release`）。

`web/package.json` 的脚本由 **Vite 纯管理**：`"dev": "vite"`、`"build": "vite build"`、`"preview": "vite preview"`，另保留 `"typecheck": "vue-tsc --noEmit"`。本地 `abcdecoder` 包（含 `.wasm`）的构建由 `vite.config.ts` 的 `ensureAbcdecoderBuilt` 插件在 `buildStart` 钩子自动执行（每个 Vite 进程一次），因此 `dev` 和 `build` 脚本本身不含任何预构建命令，干净克隆直接 `pnpm dev` / `pnpm build` 即可。

`web/package.json` 通过 `"abcdecoder": "link:../packages/abcdecoder"` 链接本地 SDK，SDK 的 `tsup` 等构建依赖装在它自己的目录里，所以首次或干净克隆只需先安装依赖（无需手动构建）：

```sh
# 在仓库根目录执行（在根目录用转发脚本，或在 web/ 目录直接执行均可）：
pnpm --dir packages/abcdecoder install --frozen-lockfile
pnpm --dir web install --frozen-lockfile

# 开发模式（Vite dev server，127.0.0.1:5173；根目录执行 `pnpm dev` 等价）
pnpm dev

# 生产构建（`vite build` → web/dist；自动在 buildStart 构建 abcdecoder 包）
pnpm build
# 类型检查（需 SDK 的 .d.ts 已生成，先跑过 pnpm build 或 pnpm build:sdk 即可）
pnpm typecheck

# 本地预览构建产物（127.0.0.1:4173）
pnpm preview
```

构建配置要点：
- `vite.config.ts` 固定 `base: "./"`，产物可直接托管到任意静态子路径（如 `/pure/sub/`），无需后端路由回退逻辑（纯 hash/单页内状态）。
- `optimizeDeps.exclude: ["abcdecoder"]` 防止依赖预打包改写 SDK 内的 `new Worker(new URL(...))` 与 `.wasm` 资源引用；`resolve` 经 `abcdecoder` 的 `"browser"` export 条件命中浏览器入口（不会把 Node 的 `worker_threads` 打进前端 bundle）。
- `server.fs.allow: [".", "../packages"]` 允许 Vite 开发服务器向浏览器提供位于 `web/` 之外的链接 SDK 目录里的 `.wasm` 静态资源（生产构建 `web/dist` 本身已内嵌资源路径，不受此限）。
- 根目录 `package.json` 提供 `dev` / `build` / `preview` / `typecheck` / `build:sdk` / `test:sdk` 转发脚本（无第三方依赖；根目录自动生成的 `pnpm-lock.yaml` 仅记录 pnpm 自身版本，不影响 `web` 与 `packages/abcdecoder` 各自独立的锁文件），所以在根目录直接 `pnpm dev` 和进入 `web/` 执行 `pnpm dev` 效果一致。
- 纯前端模式刷新回到首页，不保存文件路径；主题与字号保存在 `localStorage`。

## 界面与交互契约

独立 ABC/index 共用未关联 HAP 的标签组；每个 HAP 单独保留标签。保持 Compose 布局：单行会话与页面胶囊标签、28px 标签高度、悬停关闭图标、垂直滚轮横移标签、页面内 HAP/ABC 导航。包内条目、模块、方法、搜索结果和资源均一次拉取完整集合；模块与包文件树使用固定行高虚拟列表。同名归档条目由 entry 编号区分。资源类型在全索引过滤，所有限定条件来自实际变体。

App 组件持有 `tabId -> TabData` 映射；每个标签的远端任务、当前页签、筛选条件、搜索表单等关键状态存放在 TabData 中。切换标签只改变可见性，不重新拉取；关闭标签取消任务并销毁 TabData。模块默认请求完整恢复源码，源码为空时显示真实诊断并保留结构/方法入口；简化不可用时禁用选项并保留独立诊断。方法页的“方法源码”同样支持完整/简化切换，反汇编和调试视图不请求源码。“导入调用”标签按需请求 `module_calls`。校验和仅在点击时请求；签名信息保持“验签未实现”。Monaco 只读且不执行任何包内代码。运行资源（Monaco worker、字体、图标）全部本地打包，不依赖 CDN。

## 验证

前端验证包含三层（均不启动任何 Rust 后端服务器）：

```sh
# 1. Node 单元测试（window._abcde 挂载/外部预置复用、createTask 进度/取消迟到抑制/错误映射）
#    先跑过 pnpm build 或 pnpm build:sdk 确保 abcdecoder/dist 已生成
pnpm build
pnpm typecheck
node web/scripts/check_client.mjs

# 2. 浏览器 UI 契约测试（预置 mock window._abcde 实例，不拦截网络、无后端）
python3 -m pip install -r requirements-dev.txt   # 首次安装 Python Playwright 依赖
python3 -m playwright install chromium
(cd web && ./node_modules/.bin/vite preview --host 127.0.0.1 --port 4173 --strictPort) &
python3 -B web/scripts/check_contract.py --url http://127.0.0.1:4173

# 3. 真实 WASM 纯静态 E2E（静态服务器托管 web/dist，与 release CLI 源码逐字对比）
cargo build --release --locked --manifest-path rust/Cargo.toml -p abcde-cli
python3 -B web/scripts/check_wasm_frontend.py --dir web/dist
```

- `check_contract.py`：通过 `context.add_init_script` 在页面任何脚本运行前注入实现 `Abcdecoder` 方法的 JS mock 到 `window._abcde`，断言 bootstrap 复用该预置实例且不覆盖；覆盖标签/虚拟树、同名条目身份、完整/简化切换不重复请求、复制内容、No Code、Sendable、导入调用跳转与缓存、校验和、搜索进度与取消、资源类型与限定条件、`source_changed` 清理与重新打开、标签关闭和偏好持久化，并断言**零 `/api` 请求**、零 pageerror。报告写入 `/tmp/abcdecoder-contract`。
- `check_wasm_frontend.py`：用只读静态 HTTP 服务把 `web/dist` 挂在嵌套子路径 `/pure/sub/` 下，在真实 Chromium 中验证：`window._abcde` 接口契约（纯核心方法、无平台字段、不可写描述符）、`getMedia` 的 `blobUrl` 参数显式控制返回 `base64` 还是 `blob`、Worker 取消与重启后排队任务存活及会话自动恢复、重试后与 CLI 输出一致、ArkTS/ESM 源码剪贴板与 CLI 逐字一致、搜索与校验和、图片 Blob URL 预览（含大媒体 Blob URL 预览且零 `atob` 解码调用）、多 ABC HAP 与 `resources.index` 矩阵、非法文件报错、`.wasm` 以 `application/octet-stream` 提供时的回退加载；全程断言零 `/api` 请求、零页面异常和零 console error。

## 历史验证记录（2026-10-19，仅存档当时的内嵌服务检查，现行版本已无内嵌服务）

2026-10-19 的历史内嵌服务 CUA 检查曾覆盖真实 HAP 目录、完整模块源码、恢复失败诊断/结构入口、方法反汇编和调试 JSON、方法名搜索跳转、字符串扫描取消、资源类型全库过滤、多限定条件和关联 WebP 预览，以及关闭 HAP 返回首页，记录与截图位于当时的 `/tmp/abcdecoder-real-ui/`。当前架构已改为 `abcdecoder` WASM SDK + `window._abcde`，上述现行验证以 `check_contract.py` 与 `check_wasm_frontend.py` 为准。
