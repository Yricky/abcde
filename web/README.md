# ABCDecoder 网页工作台

基于 Vue 3、TypeScript、Vite、Monaco 与 WebAssembly 的纯前端 OpenHarmony 逆向工作台。底层解析与反编译由同仓库的 [`abcdecoder`](../packages/abcdecoder/README.md) SDK 完成，所有计算都在浏览器 Web Worker 中执行，文件不上传、不依赖后端接口。

## 功能概览

- **直接打开本地文件**：支持 `.hap` 应用包、独立 `.abc` 文件和独立 `resources.index` 资源索引；支持同时打开多个文件并在不同标签间切换。点击「点击此处选择文件」即可弹出系统文件选择器，无需额外弹窗。
- **包与类结构浏览**：HAP 文件树、Config（`module.json`）查看（带 JSON 语法高亮、查找、换行、复制以及左右面板宽度拖动调节）、模块与类成员树。
- **源码与反汇编**：模块源码支持完整（full）与简化（simplified）视图切换，恢复异常时展示具体诊断详情；方法页支持源码、反汇编（ASM）和调试信息查看。
- **搜索与调用分析**：方法名与字符串搜索（带进度与取消），模块导入调用列表与跳转，文件校验和查看。
- **资源预览**：`resources.index` 资源矩阵（按类型、名称、多语言限定条件筛选），PNG / JPEG / WebP / SVG 等图片直接在页面中预览。
- **离线签名验证**：在 HAP「签名信息」页展示包完整性摘要、CMS 签名与证书链、Profile 验签与一致性的逐项结果。离线结果只说明包未被篡改、签名与证书链密码学有效且 Profile 与包名/证书一致，不替代设备系统信任判定（不包含系统信任库根锚定、CRL/OCSP 吊销检查或上架票据与设备白名单校验）。

## 环境要求

- Node.js `^20.19.0` 或 `>=22.12.0`，pnpm 12；
- Rust stable 工具链，并安装 `wasm32-unknown-unknown` target：

```sh
rustup target add wasm32-unknown-unknown
```

## 本地开发与构建

`web` 通过本地链接依赖 `../packages/abcdecoder`。首次或干净克隆只需分别安装两个目录的依赖（`dev` 和 `build` 会自动构建本地 `abcdecoder` 包及其 WASM 文件，无需手动预编译）：

```sh
# 在仓库根目录执行
pnpm --dir packages/abcdecoder install --frozen-lockfile
pnpm --dir web install --frozen-lockfile

# 开发模式（Vite dev server，默认 http://127.0.0.1:5173）
pnpm dev

# 生产构建（输出 web/dist）
pnpm build

# TypeScript / Vue 类型检查（建议先执行过一次 pnpm build 以生成 SDK 类型声明）
pnpm typecheck

# 预览生产构建产物（默认 http://127.0.0.1:4173）
pnpm preview
```

以上脚本也可以进入 `web/` 目录后执行（不带 `--dir`）。

## 静态部署

`pnpm build` 产出的 `web/dist` 是完全自包含的静态站点（包含 HTML、JS/CSS、Monaco worker、字体、图标、Web Worker 脚本和 `.wasm` 文件），不依赖任何服务端接口：

- 构建使用相对路径 `base: "./"`，可直接放到静态服务器根目录或任意子路径下（例如 GitHub Pages 的项目路径）。
- 请通过 HTTP(S) 访问页面；浏览器在 `file://` 协议下会拦截 ES Module、Worker 与 WASM 加载。
- 若部署环境设置了严格的 Content-Security-Policy，请允许 `'wasm-unsafe-eval'` 以及同源/blob Web Worker（`worker-src 'self' blob:`）。
- 若服务器未将 `.wasm` 的 MIME 类型配置为 `application/wasm`，前端仍可回退加载，但建议在服务器上正确配置。

## 工作原理简述

- 页面加载时初始化 `abcdecoder` SDK（WebAssembly 在 Web Worker 内运行），组件通过统一的任务封装调用解析接口，支持进度显示与任务取消。
- 取消正在执行的耗时计算时会重建 Worker，并自动恢复已打开的会话，已经排队的其他任务不受影响。
- 大图片等媒体通过 Blob URL 直接预览，避免在浏览器主线程做 base64 编解码。
- 高级集成场景下，宿主页面也可以在加载工作台之前通过 `window._abcde` 预置一个符合 `Abcdecoder` 接口的实例供工作台使用。

## 验证

项目提供三层验证脚本（详见 `web/scripts/`）：

```sh
# 1. Node 单元测试：任务进度/取消/错误映射等客户端逻辑（需先执行过 pnpm build）
pnpm build
node web/scripts/check_client.mjs

# 2. 浏览器 UI 契约测试（使用内置 mock 的 Abcdecoder 实例，验证交互逻辑）
python3 -m pip install -r requirements-dev.txt   # 首次安装 Python Playwright 依赖
python3 -m playwright install chromium
(cd web && ./node_modules/.bin/vite preview --host 127.0.0.1 --port 4173 --strictPort) &
python3 -B web/scripts/check_contract.py --url http://127.0.0.1:4173

# 3. 真实 Chromium + WASM 端到端测试（纯静态托管 web/dist，并与 release CLI 结果对比）
cargo build --release --locked --manifest-path rust/Cargo.toml -p abcde-cli
python3 -B web/scripts/check_wasm_frontend.py --dir web/dist
```

第 3 项测试还会用临时测试密钥通过 OpenSSL 现场生成签名的 HAP，验证浏览器 WASM 下的真实验签与篡改检测；测试中不会使用任何真实私钥或商业应用包。
