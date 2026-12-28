# ABCDecoder 网页工作台

Vue 3 / TypeScript / Vite / Monaco 前端，通过同源 `/api` 连接本机 Rust 服务。生产组件只显示服务返回的真实解析结果；没有示例数据、模拟恢复状态、浏览器上传或导出功能。

## 运行

使用 Node `^20.19.0 || >=22.12.0` 和 pnpm：

```sh
cd web
pnpm install --frozen-lockfile
pnpm dev
```

开发页面位于 `http://127.0.0.1:5173`，将 `/api` 代理到本机 Rust 服务 `http://127.0.0.1:16566`。代理仅为开发改写 Host / Origin，生产页面与 API 由同一个 Rust 服务在 16566 提供。`pnpm build` 先检查 Vue / TypeScript，再生成 Rust 内嵌所需的 `web/dist`。

首页打开对话框支持填写本机服务上的文件路径，或通过 `/api/dialog` 调用系统选择框。原生选择框返回空路径时保持当前页面。独立 ABC/index 共用未关联 HAP 的标签组；每个 HAP 单独保留标签。主题与代码字号保存到本地，刷新回到首页，不保存路径历史。

主框架继续采用确认的 Compose 布局：单行会话与页面胶囊标签、28px 标签高度、悬停关闭图标、垂直滚轮横移标签、页面内 HAP/ABC 导航。没有新增全局品牌栏、全局侧栏或状态栏。包内条目、模块、方法、搜索结果和资源均一次拉取完整集合，不再有分页请求；模块与包文件树使用固定行高虚拟列表，展开、折叠与过滤行为对齐 Compose 的 `TreeStruct`/`TreeModel`。同名归档条目由 entry 编号区分。资源类型在全索引过滤，所有限定条件来自实际变体。

App 组件持有 `tabId -> TabData` 映射；每个标签的远端任务、当前页签、筛选条件、搜索表单等关键状态存放在 TabData 中，视图只负责渲染和读写 TabData。切换标签只改变可见性，不重新拉取远端数据；关闭标签时取消任务并删除对应 TabData。滚动位置、Monaco viewState 和树展开状态仍由组件本地维护，不写入 TabData。模块默认请求完整恢复源码，源码为空时显示真实诊断并保留结构/方法入口。方法只计算所选视图；No Code 不生成替代代码。校验和仅在点击时请求。签名信息保持“验签未实现”。Monaco 只读且不执行任何包内代码，模型标识包含会话、条目、对象和视图，在视图卸载时释放。

所有后台操作由任务 ID 轮询驱动。取消、切换视图和卸载时中止所属任务并忽略迟到结果；连接失败后尽力取消服务任务。`source_changed` 会撤掉该会话内容，要求重新打开。媒体只通过同源受控路由展示，不执行 HTML。

## 验证

```sh
pnpm build
node scripts/check_client.mjs
python3 scripts/check_contract.py --url http://127.0.0.1:5173
```

运行 Python Playwright 脚本前，先在仓库根目录安装固定版本的 Python 依赖，并按需安装 Chromium：

```sh
python3 -m pip install -r requirements-dev.txt
python3 -m playwright install chromium
```

用已构建的内嵌网页验证真实 HTTP 接口时，在 `web/` 目录运行以下命令。需要 Python Playwright 和 Chromium（依赖见上方 `requirements-dev.txt`），不需要预留固定端口。

```sh
cargo build --release --locked --manifest-path ../rust/Cargo.toml --workspace --bins
python3 scripts/check_recovered_source.py
```

脚本启动独立的 `abcdecoder --port 0` 子进程，自动绑定空闲本地端口并从启动行读取实际端口，打开仓库中的 Sendable 样例，逐字比较前端复制内容与 CLI 两种源码，核对两次跳转的反汇编行号、调用指令和请求缓存。剪贴板写入只发生在测试页面内。脚本结束时关闭该子进程，不接入任何其他已运行的工作区，也不占用固定 16566 端口。手动启动服务时默认监听 `127.0.0.1:16566`，也可用 `abcdecoder --port <端口>` 指定端口。

客户端测试验证异步创建后取消、轮询连接失败、源失效、取消后的迟到结果。浏览器契约测试需 Python Playwright / Chromium；它拦截测试浏览器中的 API 并使用显式测试响应，覆盖全量模块/包文件虚拟树、同名条目身份、标签切换不重新请求、只读源码/调试、恢复诊断、No Code、资源类型与动态限定条件、搜索取消、文件变化、标签关闭和偏好。报告写入 `/tmp/abcdecoder-contract`，不进入仓库。**该契约测试不证明 Rust 解析正确性、真实 HAP 流程或 macOS 原生文件选择已经验收。**

运行资源均来自本机，包括 Monaco worker、图标与字体，不依赖 CDN。界面图标沿用原 Compose 工程的 SVG（含明暗两套变体，JetBrains 图标为 Apache-2.0），已静态复制保存在 `public/ic`（Kotlin 工程已归档，构建不依赖其目录）；没有 Compose 对应资源的少数图标保留内联回退。JetBrains Mono 的 OFL 许可位于 `public/fonts/OFL.txt`。Monaco 主包构建仍有大 chunk 提示；功能与类型检查不受影响。

2026-10-19 的生产内嵌服务 CUA 检查已覆盖真实 HAP 目录、完整模块源码、恢复失败诊断/结构入口、方法反汇编和调试 JSON、方法名搜索跳转、字符串扫描取消、资源类型全库过滤、多限定条件和关联 WebP 预览，以及关闭 HAP 返回首页。Monaco 只读，检查期间未记录浏览器 warning/error。记录与截图位于 `/tmp/abcdecoder-real-ui/`。此项检查使用路径输入；不包含系统文件选择框的实际选取，也没有改写原始 HAP 来触发文件变化。

同日最终 Release 服务补验：成功模块的附加恢复诊断可展开；真实 `string` 引用扫描返回匹配项并明确显示跳过的 2 个 UTF-16 引用及诊断，结果仍可跳转方法。相关截图为 `/tmp/abcdecoder-real-ui/source-diagnostic-release.jpg`、`partial-search-release.jpg`，记录为 `final-release-report.json`。

模块源码页支持“完整源码 / 简化源码”选择，默认完整源码。两份内容由 Rust 返回，前端不解析或改写源码；切换保留在模块标签状态中，无额外请求，复制按钮使用当前显示内容。简化不可用时禁用对应选项，独立显示简化诊断，完整恢复状态不受影响。浏览器契约测试覆盖切换、复制、标签/结构页往返、不同标签独立状态和简化失败回退。

方法页的“方法源码”也支持完整与简化切换。Rust 在同一个源码任务中返回两份结果，反汇编和调试视图不请求源码。模块和方法分别保存显示选择，复制使用当前内容。简化失败时完整源码继续可读。浏览器契约测试覆盖方法源码切换、复制和切回反汇编后的状态保留。

模块的“导入调用”标签首次打开时单独请求 `module_calls`。表格显示从调用点沿函数内赋值和属性读取追溯到的候选导入，包含 eager / lazy 阶段和模块请求。可按方法、依赖、属性、指令或 PC 筛选，点击方法可在反汇编中定位原指令。空参数列表显示为 `()`，其他调用显示为 `(…)`，悬停显示实参数量或动态参数列表。动态键显示为 `[…]`。同一调用可能有多个来源，循环、截断、无法定位和展示上限都会单独提示。结果仅覆盖能恢复模块 IR 且能关联到调用指令的来源，运行时目标还可能受动态分派影响。

结构信息可以独立查看 Sendable 类、成员、字段类型掩码和解析诊断。需要 Ark 语法的源码使用 `.ts` 标签。完整模块恢复失败时仍可查看已解析的元数据和反汇编。
