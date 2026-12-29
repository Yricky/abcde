# Rust ABC → Oxc 反编译链路

字节源验证命令：

```sh
cargo build --locked --manifest-path rust/Cargo.toml -p abcde-core --target wasm32-unknown-unknown
cargo run --manifest-path rust/Cargo.toml -p abcdecoder-server --example source_probe -- /path/to/sample.abc
cargo run --manifest-path rust/Cargo.toml -p abcdecoder-server --example source_probe -- /path/to/sample.hap
cargo run --manifest-path rust/Cargo.toml -p abcdecoder-server --example dialog_probe
```

`source_probe` 输出读取次数、字节量和耗时，不输出私有模块源码。`dialog_probe` 从主线程打开原生文件选择框，后台请求线程收到选择/取消结果后输出 JSON。 macOS 主线程在对话框结束后继续处理 AppKit 事件，避免取消后的窗口清理停住；`cargo run --manifest-path rust/Cargo.toml -p abcdecoder-server --example dialog_event_loop_probe` 验证空闲期间原生主队列和退出仍可响应。自动化尚未验证实际选择操作，编译通过不等于该项验收通过。

Rust workspace，当前版本 0.11.0。直接读取 ABC 或 HAP 中的 ABC，将支持的方法体和 ESM 初始化恢复为 JavaScript；现有 Kotlin 工程无需改动，也不需要 Gradle。

当前拆分为 `core`（lib 名仍为 `abcde`）、`cli`（可执行文件仍为 `abcde`）和 `server-app`。`core` 接受不强制 Send/Sync 的 `ByteSource`，包含 HAP、旧布局及 RestoolV2 资源索引与 ABC/Oxc 纯逻辑，已通过完整 WASM 编译。CLI 默认构建命令保持不变。

Web 已接入实际 Rust 服务：服务端路径打开 HAP/ABC/index，浏览目录、配置、证书、模块、方法和资源；只读 Monaco 展示恢复源码、反汇编和 Debug 信息。保持已确认的 Compose 标签页与页面内导航，不增加全局顶栏/侧栏。恢复失败显示真实诊断，完整源码和方法片段不混算。`check_code_sign` 仍明确未实现。

在仓库根目录构建并启动：

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo build --locked --release --manifest-path rust/Cargo.toml -p abcdecoder-server
rust/target/release/abcdecoder
```

浏览器访问 `http://127.0.0.1:16566/`。程序内嵌前端资源，运行时无需 Node/JVM；端口占用时退出报错。开发方式见 [web/README.md](../web/README.md)。原生文件选择框已接线，但实际选择/取消的 macOS 人工验收仍待完成；可直接使用路径打开。

服务以一个后台线程持有纯 core 对象，队列上限 16、保留 128 个完成任务；源文件变化使缓存结果失效。压缩 HAP 条目按需流式落临时文件，关闭或取消回收，崩溃遗留文件在下次解压时按所有者标记与锁清理。取消是协作式的：解析/反编译/解压需等当前 core 调用返回，搜索逐方法检查，checksum 逐次读取检查。 字符串搜索对无法解码的方法/引用保留有界诊断并明确标注结果不完整，继续返回可读取的匹配项；不将无效 UTF-16 静默替换成源码。

RestoolV2 当前明确支持 `6.1.0.003`，其他 V2 版本明确拒绝。V2 元数据索引采用 128 MiB 保守分配预算，单项及变体/name 查询采用 64 MiB 结果预算；超限返回明确错误。它与 Kotlin 旧布局使用不同解码器，名称和值按范围读取；真实样本全部 17,613 个 ID、203,249 个变体与独立布局读取程序逐项摘要一致。新增 ABC 结构查询位于 `core/src/browse/`，包括 header/index/foreign、注解/proto、literal/debug/LNP、反汇编展示、范围遍历和流式 Adler-32 校验。接口与验证边界见 API 对齐清单。

```text
HAP / ABC
  → 边界检查、版本检查、类与方法、异常表、MSL 索引和 MUTF-8
  → ISA 指令解码（保留偏移、操作数类型）
    ├─ 结构索引和上下文发现 → 创建关系、类归属、模块槽位、可选的上下文模板
    └─ 字节码 CFG、异常分派、常量池、词法环境与模块绑定、递归恢复
        → 一套有类型的源码 IR（语句携带所属方法和指令偏移）
          ├─ 借用原始 IR → 绑定、控制流、活跃性、到达定义和调用来源
          └─ 完整 IR 或经过简化的副本 → Oxc AST → Codegen
              → Parser 和 SemanticBuilder 校验
```

`method-ir`、`module-ir` 和 `context-ir` 可以直接导出分析结果。单方法和模块恢复都不需要预先建立全包索引。只有使用 `context-ir` 时需要选定创建路径。控制流图和分析表从当前快照派生，变更 IR 后重新分析。完整与简化两条输出路径都从 IR 直接构造 Oxc AST，生成后才重新解析以校验语法和作用域。Ark 特有语法另用本地 es2abc 回编译检查。

最近一次全量验证见 [P0 模块恢复结果](#p0-模块恢复结果)和[双包回归结果](#2026-12-29-batch-10-迭代器取值与模块覆盖率)。[源码 IR 与数据流分析](#源码-ir-与数据流分析)介绍独立查询接口。

## 使用

需要 Rust 和 Node。本轮使用 Rust 1.99.1、Node 26.11.1 验证。Cargo 声明最低 Rust 1.94。Oxc 固定为 0.137.0，依赖版本由 `Cargo.lock` 锁定。

在仓库根目录执行：

```sh
cargo build --release --locked --manifest-path rust/Cargo.toml

# 列出方法偏移、名称、所属 record、寄存器数和代码长度
rust/target/release/abcde inspect sample.hap --filter get --limit 20

# 同一 HAP 中有多个 ABC 时，单方法操作必须选择 --entry
rust/target/release/abcde disasm sample.hap --entry ets/modules.abc \
  --method 0x39b7e9 --out instructions.json

# 导出单方法 IR 和分析结果，无需生成源码
rust/target/release/abcde method-ir sample.hap --entry ets/modules.abc \
  --method 0x39b7e9 --out method.analysis.json

# 生成单方法 JS，以及包含 CFG、typed IR 和字节码来源偏移的 sidecar
rust/target/release/abcde decompile sample.hap --entry ets/modules.abc \
  --method 0x39b7e9 --out method.js --ir method.ir.json

# 含恢复出的 import 时使用模块文件；需原始依赖或提供对应 loader
rust/target/release/abcde decompile sample.hap --entry ets/modules.abc \
  --method 0x39bb79 --out method.mjs --ir method-with-imports.ir.json

# 单方法保留 import lazy，输出 ArkTS 片段
rust/target/release/abcde decompile rust/server-app/tests/fixtures/lazy-import.abc \
  --method 0x130 --format arkts --view simplified --out change.ts
rust/target/release/abcde scan sample.hap --format arkts --out /tmp/ark-method-report

# 按完整 record 名恢复模块初始化、共享绑定与导出
rust/target/release/abcde module sample.hap --entry ets/modules.abc \
  --record 'exact-record-name' --out module.mjs --ir module.ir.json

# 使用公开样例导出简化模块，同时保留原始 IR
rust/target/release/abcde module rust/core/tests/fixtures/array-flow/o2.abc \
  --record '&arrayflow&1' --view simplified --out array.mjs --ir array.ir.json

# 单独导出已验证的 CommonJS 包装函数体
rust/target/release/abcde module rust/core/tests/fixtures/commonjs/o2.abc \
  --record '&legacy&1' --format commonjs --view simplified --out legacy.cjs --ir legacy.ir.json

# 按 record 扫描模块恢复，默认保存前 20 个成功模块
rust/target/release/abcde scan-modules sample.hap --out /tmp/abc-module-report

# 保存每个完整恢复的模块；用实际 .mjs 文件数衡量模块覆盖率
rust/target/release/abcde scan-modules sample.hap --out /tmp/abc-module-files --emit-all

# 恢复 Ark import lazy；输出 .ts，需要 Ark 编译器/运行时
rust/target/release/abcde module sample.hap --entry ets/modules.abc \
  --record 'exact-record-name' --format arkts --out module.ts --ir module.ir.json
rust/target/release/abcde scan-modules sample.hap --format arkts \
  --out /tmp/abc-ark-module-files --emit-all

# 全量扫描全部 ABC、全部方法；默认只保存每个 ABC 的前 20 个成功样本
rust/target/release/abcde scan sample.hap --out /tmp/abc-report

# 独立建立所有 ABC 的上下文索引，不要求父函数能够生成完整源码
rust/target/release/abcde index-contexts sample.hap --out /tmp/abc-context-index

# 从 abc-N/contexts.jsonl 选择明确的上下文 ID，恢复带外层绑定需求的 IR
rust/target/release/abcde context-ir sample.hap --entry ets/modules.abc \
  --context 'context-id-from-index' --out /tmp/context.ir.json

# 可选：保存每个成功方法的 JS/IR；真实大包会产生很多文件
rust/target/release/abcde scan sample.hap --out /tmp/abc-report-all --emit-all
```

方法 offset 是 ABC 文件中的方法记录地址；指令 offset 是相对该方法 Code 的偏移。方法选择默认十进制，`0x` 前缀表示十六进制。`--out`/`--ir` 不覆盖已有文件，扫描要求新目录。

当前机器默认的 macOS 27 SDK 与已选 linker 不匹配。若本机链接报 SDK 架构错误，可在以上 Cargo 命令前设置已安装的 SDK：

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk
```

库接口为 `abcde::decompile(&abc, &method, &isa)`，返回 `source`、typed IR、CFG、状态机标记、诊断和被消除的指令偏移。新增 imports、导入槽位及原始名称、局部词法槽位及调试名称提示、词法环境/常量缓冲区计数。`decompile_decoded` 可复用已解码指令；批量调用优先使用 `decompile_decoded_with_isa` 复用 ISA。`closures` 记录父/子方法、创建指令、`creation_opcode`（definefunc、definemethod 或 createobjectwithbuffer）、FunctionKind、name/length 和捕获环境身份；词法槽位携带 owner_method，区分不同函数的同偏移分配。CFG、`state_machine`、隐藏参数/词法指令的消除偏移仅描述根方法；closures、带 owner 的绑定来源和特性计数包含已展开的子函数。`emit_with_imports` 直接构造包含 import 的 Oxc Program。

### 混合模块包与 CommonJS

单条 \`module\` 命令按指定格式严格校验。默认 \`esm\` 生成 \`.mjs\`，\`arkts\` 生成 \`.ts\`，\`commonjs\` 生成由加载器调用的 \`.cjs\` 函数体。批量命令 \`scan-modules --format arkts\` 按记录保留两类加载方式，在同一份报告里区分 \`recovered_arkts_module\` 和 \`recovered_commonjs_module\`。后者计入 \`emitted\` 和 \`emitted_commonjs\`。前端自动选择格式，源码标签页和复制操作均支持完整、简化两个视图。

CommonJS 恢复会核验入口的标记、参数个数、\`Reflect.apply\` 调用、接收者、参数数组写入顺序和目标函数归属。生成的函数体依赖原有加载器提供 \`exports\`、\`require\`、\`module\`、\`__filename\`、\`__dirname\` 五个参数，\`this\` 指向初始 \`exports\`。运行时的 \`require\` 保留为普通调用，静态导入统计不包含这些调用。丢失包装参数、替换接收者或添加未识别的入口副作用都会阻止生成。

\`module-ir\` 的 \`entry_method\` 指向字节码入口，\`metadata.commonjs\` 保存入口方法、函数创建和调用位置、形参及接收者。主体 IR、CFG 和初始化统计对应 \`body_method\`。CommonJS 没有 ESM 模块字面量，序列化时省略 \`offset\`。库调用可通过 \`recover_module\` 获取 IR 并用 \`archive_format()\` 选择输出格式。Oxc 在五参数函数作用域内校验这两种视图。SDK 回编译探针对这些记录使用 \`--commonjs\` 并重新核验入口。

## 上下文发现与函数生成

`abcde::context::ContextIndex::build(&abc, &isa)` 独立于完整源码生成。第一遍遍历方法、创建指令和模块元数据，保留函数创建点、构造器/成员引用及槽位别名；第二遍从可验证入口传播环境和模块状态。父函数不能生成源码，并不意味着它的子函数没有可用上下文。无法证明的状态和不支持的协议保留诊断，结构关系不会因此全部消失。

索引中的上下文通过显式创建路径区分。同一方法由不同创建点引用时，不会默认挑选某个父函数，也不会仅凭原始名称猜测捕获关系。捕获描述环境所属方法、分配 PC、大小和初始化状态，不记录猜测的运行时值。相关函数中不安全的共享写入或未证明的效果会使受影响的捕获证明失效。模块索引保留 regular/namespace imports、请求、local export 槽位及别名；发现元数据并不证明依赖能够链接或模块能够执行。

通过对象缓冲区布局验证的方法在创建关系中标为 `object_method`，同一个创建 PC 下的不同方法按字面量位置区分。只有能够证明捕获状态的路径才会生成上下文。方法需要和所属对象一起生成，`lower_template` 拒绝将其提取成独立函数。

对经过验证的循环，`capture[].iteration_pc` 标识 `for…of` 的迭代器获取位置或计数循环的条件块。它和 `allocation_pc` 都是方法内的静态位置。不同轮次在同一位置产生的环境彼此独立。

`index-contexts` 在每个 `abc-N` 下分别输出 `methods.jsonl`、`records.jsonl`、`creations.jsonl`、`sendable-classes.jsonl`、`contexts.jsonl` 和 `diagnostics.jsonl`，汇总记录输入哈希与预算截断情况。索引完成不等于所有上下文可用。关系数、上下文实例数、拥有上下文的不同方法数均独立于 `scan` 的源码成功数。

`index.lower_template(&abc, &isa, context_id)` 和 `context-ir` 只消费选定的已证明上下文，返回函数 IR、来源及外层词法/模块绑定需求。输出类型为 `contextual_function_ir_template`，`standalone_callable` 为 false；它需要嵌入真实共享绑定所在的作用域，不能直接当成可调用 JS，也不计入独立源码覆盖率。类成员、构造器和 super 仍需要完整类装配语义，不能仅凭归属索引作为普通函数生成。

## 当前支持范围

- ABC 版本明确允许 `12.0.6.0`、`13.0.1.0` 和 `24.0.0.0`，完整解析器与按需浏览器共用白名单；未知版本及未验证的小版本仍拒绝。ABC 24 已用真实 es2abc O0/O2 样本验证容器、浏览、解码及普通模块恢复，覆盖导入导出、闭包、类和 receiver 调用。指令 schema 已是 `24.0.0.0`，新增的 6 个 `callthis*withname` 指令可正确解码、保留原始名称，但源码 lowering 尚未实现；版本适配不等于全指令/全运行时协议支持。 真实 O0/O2 的 `.mjs → ABC24` 回编译、双 ABC HAP 入口和 394 项工作区测试通过，详见 ABC24 基础适配报告。
- 原始值、字符串、寄存器与参数、算术/比较/位运算、ToBoolean、自增自减、空对象/数组、属性读写、普通调用、显式 receiver 调用、构造调用、return/throw。
- `jmp`、`jeqz`、`jnez`：按 Ark interpreter 的布尔值/数值判断语义处理，不替换成宽松相等判断。自增自减保留 BigInt/ToNumeric 行为。
- 无环 CFG 尝试恢复 `if/else`。共享尾块只在对应路径上执行，必要时由局部布尔变量控制。受保护区域可恢复已验证的单入口循环。普通 CFG 无法结构化时仍可输出 `while/switch` 状态机，受保护区域必须能直接结构化。
- 仅消除无副作用且目标局部寄存器在整个方法中从未被读取的隐藏参数复制。范围调用的隐式寄存器读取也纳入检查；活跃的 FunctionObject/NewTarget 仍然报错。
- 保留 getter、调用等操作的求值顺序。显式 receiver 调用使用标准 `Reflect.apply`，相应结果带有“该 intrinsic 不得被应用替换”的诊断。
- 保留类字段、FunctionKind 原始信息和 debug 指针；惰性解析 ModuleRecord、普通字面量数组、作用域名称缓冲区。模块模式使用 local/indirect/star exports 生成真实导出声明。
- `createobjectwithbuffer` / `createarraywithbuffer` 支持字符串、整数、double、布尔值和 null。每次执行创建新对象/数组，保留属性顺序和计算属性 `__proto__` 的数据属性含义。数组中的方法、访问器和类型化缓冲区仍拒绝。对象 INTEGER 高位为 1 时，已核对的运行时分支存在 signed/unsigned 差异，暂时拒绝，数组按已核对的 uint32 语义处理。
- 对象缓冲区中的普通和异步方法按字符串键、方法引用、`MethodAffiliate` 三项读取。在创建对象的指令处捕获词法环境和模块状态，输出原生方法语法，使 `super` 绑定到实际对象。默认值计算保留在函数体内，必要时在首个可选参数上生成 `= void 0` 来保留函数长度。名称不匹配、重复的方法键、缺失长度及未知方法类型均拒绝。
- `Accessor(0)` 在原键位置创建可枚举、可配置的空访问器。后续指令按实际执行顺序安装 getter 或 setter。生成的属性描述符依赖标准 Object 和 Reflect 内置函数。
- `ldexternalmodulevar` 及 wide 形式按真实 **regular import 槽位**恢复 named/default import 活绑定，保留原始 OHM URL，不猜 npm 路径。只有后续在可观察操作前检查 Hole 的模式才接受，允许跨过无副作用的寄存器复制。缺少检查或把检查延后到调用、分支、属性写入之后的情况会拒绝，避免提前抛出 TDZ 错误。
- `getmodulenamespace` 按 **module request 索引**恢复 namespace import。仅接受能在同一 ABC 中验证为 ESM 的目标；native、CommonJS、JSON、跨 HAP 或未解析的目标不会被错误转换成通用 ES namespace。
- `newlexenv`、`newlexenvwithname`、`ldlexvar`、`stlexvar`、`poplexenv` 与 Hole 检查经过 CFG 数据流分析。记录分配点、深度、槽位、初始化状态及内部环境值；合流要求环境栈一致，不能证明值可用时拒绝。可表示的局部槽位输出 `let`，原始名称保留为 sidecar 提示，不凭名称猜捕获关系。`newlexenv` 写入累加器的内部对象不能泄漏到普通 JS 运算。

- `definefunc` 用真实 MSL MethodId 查找子方法并递归降低，直接构造匿名普通函数/箭头函数 AST。FunctionKind 按 bits 8–15 解码（已修复此前误读索引区编号的问题）。接受普通函数（kind 1）、箭头函数（kind 2）、经协议验证的异步函数（kind 4）和异步箭头函数（kind 6）。ArkTS 模块另支持验证过的并发函数（kind 7）。generator 和独立 Sendable 函数协议仍未支持。
- `definemethod` 的普通方法（serialized FunctionKind 0）及经证明的异步方法（kind 4）恢复为原生 object method，再提取函数值；保留动态 this、arguments、不可构造性、无 own prototype、每次创建的独立身份及 name/length。所有子函数体仍递归验证。只有创建点可证明 home object 是对象时才接受。如果方法需要访问 `super`，还须证明它属于类构造器或类的原型。`definegettersetterbyvalue` 的安装和名称变化协议及普通 await 已接入；generator 与未知的 home-object 协议继续拒绝。
- 捕获通过所属方法、环境分配点和槽位定位，父子函数与兄弟函数共享可写的 `let` 绑定。遇到延迟初始化时，`lexical_slots[].initialized_binding` 区分从未初始化和已写入 `undefined`。如果创建后、首次可能调用前必然写入了该槽，`initialized_before_call` 记录写入 PC。创建瞬间的 `initialized_slots` 仍反映当时的真实状态。没有这份证明时，读取必须有等价的 TDZ 检查。
- 已验证的 `for…of` 把捕获变量和初始化标记放在循环体内。计数循环只有在每个槽都能按原顺序保存和恢复、更新段不创建闭包且控制流入口明确时，才允许两个分配点代表同一个逻辑槽。每轮在循环头创建独立绑定，增量表达式作用于下一轮的副本。未初始化的槽只能在私有复制段中传递，普通读取和捕获仍需证明初始化。
- 箭头函数通过已恢复的词法槽位获取捕获值；活跃的隐式 this/new.target/FunctionObject、arguments 用法仍拒绝。已证明无用的隐藏参数复制会删除。普通嵌套函数保留动态 this、arguments 和可构造性。
- 嵌套函数的 `.name` 按 MethodLiteral 规则解码，`.length` 使用 definefunc 的显式操作数；用 `Object.defineProperties` 和无原型描述符设置元信息，输出诊断说明依赖未被替换的标准 intrinsic。显式 ESCallType annotation 暂时拒绝，缺失时采用运行时默认的三个隐藏参数。
- 子函数 imports 合并到同 record 的模块片段中，保持活绑定；跨 record 定义暂不接受。递归展开的上限为 16 层、1,024 个不同方法、2,048 个方法实例和 10 万条嵌套指令。单个方法最多展开 127 次，各创建点保留独立的捕获环境。循环引用会报错。

`decompile` / `scan` 的成功输出仍是**方法体恢复结果**。没有 import 的结果标为 `strict_callable_method_body`，带 import 的结果标为 `es_module_method_fragment`。后者不是完整模块：没有恢复初始化顺序、side-effect-only imports 或导出变量状态。顶层方法仍是调用投影，需调用者提供原始调用环境；嵌套 definefunc 已保留受支持的函数种类和经证明的捕获。派生类仅支持下述经验证的构造协议；尚未恢复独立扫描时缺失的外层环境、无有效 TDZ 检查的延迟读取/循环捕获、未证明的 async/generator 协议和 TypeScript 类型。调用者需提供原有 this、实参、全局环境及依赖链接方式。函数和局部参数采用合成名称，部分结果仍带有较多寄存器临时变量。

`module` / `scan-modules` 新增独立的 `recovered_es_module` 输出：选择 record 的唯一 `func_main_0`，按首次 `stmodulevar` 的实际位置生成 `let`，后续写入及嵌套函数共享同一绑定。保留 local export 别名、named/default/namespace imports、未读取的静态导入、indirect/star exports 和原始请求顺序。模块 API 为 `abcde::module::decompile(&abc, record_name, &isa)`，sidecar 包含模块元数据及带 owner 的槽位来源。

当前模块恢复接受普通 ESM、经证明可结构化的初始化控制流和已支持的闭包/类树。对模块槽分别分析“必定初始化”和“可能初始化”，异常边使用抛错指令前的状态；每条正常完成路径必须初始化全部 local export。首次赋值保留在实际位置，且生成结果必须是模块顶层唯一的原生 let 声明；不会提前声明为 undefined。分支后合流的首次初始化可以恢复，条件初始化、多首次赋值点、块内导出声明、早期 return 和初始化器状态机仍拒绝。子函数使用的槽可由创建时的状态或首次可能调用前的必经写入证明初始化。后者单独记录在 `module_initialized_before_call` 中。可能未初始化的读取仍需要经证明的 Hole 检查。无法在同一 ABC 验证为普通 ESM 的请求保留原字符串，并产生 `unverified_module_dependency` 警告；namespace 对象读取仍须验证目标 ESM。模块自身的 shared、top-level await 等不支持形态继续拒绝；lazy 请求按下述输出格式处理。依赖包含 lazy 请求不再直接阻断父模块。输出保留原始请求，需要调用者提供对应模块及 loader；尚未自动导出整包依赖图。

模块 lazy 恢复读取拥有者 record 的 `moduleRequestPhaseIdx` 原始阶段表（`u32 count + count × u8`），校验偏移、长度、预算、请求数量及 0/1 阶段值。`ModuleRecord.request_phases` 按请求索引保存，`Import` 同时记录请求索引和阶段，因此同一 URL 的 eager/lazy 请求保持独立。裸 `module_record_at` 没有拥有者信息，其阶段保持未附加状态；命名 `module_record` 才能提供完整阶段。

普通 `callruntime.ldlazymodulevar` / `callruntime.wideldlazymodulevar` 按 regular import 槽位恢复为显式 `LazyImportRead`，保留活绑定、重复读取及结果未使用的读取；操作属于 `MayThrow`，异常状态使用原始指令前状态。读取和 Hole 检查之间只允许无副作用的复制。若 catch 读取了中间写入的寄存器，必须证明该复制在每条到达路径上都保持原值，且异常分派相同。子函数、类方法和已支持的 async 函数共用同一导入绑定。

`--format esm` 是默认格式，继续输出普通 `.mjs` 并拒绝模块自身的 lazy 请求。`--format arkts` 使用 `decompile_with_format(..., ModuleFormat::ArkTs)`，输出 `recovered_arkts_module` / `.ts`，按请求顺序生成 `import lazy`，保留未读取的 lazy 绑定且不为 lazy 请求生成 eager bare import。导入声明由 AST 按语句装配。Oxc 验证普通导入投影，sidecar 明确标记 `oxc_projection_ark_imports_unchecked`，完整 Ark 语法另外由 es2abc 验证。服务端为包含 lazy 请求、并发函数或已解析 Sendable 类的模块选择 Ark 输出。页面显示对应扩展名和请求阶段。验证过的 Sendable 类成员可读取 eager 和 lazy 外部绑定。懒加载间接导出只复用同一请求索引下同名的导入绑定。直接生成 `export ... from` 会新增立即加载的请求。仍拒绝懒加载命名空间、缺少对应绑定的间接导出和懒加载星号导出。

属性定义覆盖 `definepropertybyname`、`definefieldbyname`、`callruntime.definefieldbyvalue/index`，保留 own data property 的属性、ACC 和异常行为。`stownbyname/value/index` 及已有 wide 形式跟踪未逃逸的新对象和数组。当别名、捕获和隐式参数区间均能证明分配对象保持私有时，可跨越无关调用、构造、强制转换和前向分支合流。支持 `[{ routeName, builder }]` 等嵌套初始化。对象逃逸时撤销其全部别名的证明。未知 receiver、访问器、计算键和不明确的合流继续保守处理。新建类及 prototype 作为同一身份族跟踪，接受可证明兼容的数据属性写入，保留不可枚举属性。特殊键、已有 accessor 和未知 receiver 继续拒绝。

派生构造器中，成功的 `throw.ifsupernotcorrectcall` 保留无关私有数组的状态。对 `[...items, next(), tail]` 一类数组，先验证展开前缀、异常出口和紧邻的长度读取。只有索引来自同一私有展开结果的长度或其递增值时，才允许通过 `stownbyvalue` 写入。任意计算键或逃逸的数组仍会被拒绝。

`definegettersetterbyvalue` 恢复经过证明的 getter/setter 安装：键转换仅执行一次，保留函数命名、缺失 accessor 半边、descriptor 更新、失败及 ACC 写入顺序。支持未逃逸的对象、类和 prototype 及已恢复的 definemethod；未知 home object、逃逸函数和不安全的计算键继续拒绝。使用无原型描述符和标准 Object/Reflect intrinsic，符号命名依赖标准 `Symbol.prototype.description`；应用替换这些 intrinsic 的情形未被支持。

类恢复支持 `defineclasswithbuffer`：数据流明确证明 superclass 寄存器来自 `ldhole` 时，生成不带 extends 的真实 class AST；证明为普通 JS 值时生成 `class extends`，保留父表达式的一次求值、`extends null` 和无效父值在定义时抛错的行为。完整校验 class literal 的 key/method/affiliate 三元组与实例成员数，构造器接受 FunctionKind 0/1，成员接受 0 或经过 async 协议证明的 4；实例方法放在 prototype，静态方法放在类对象。保留类不可直接调用、方法不可构造、构造器返回值处理、动态 this、prototype/constructor 链及不可枚举成员描述符。name 来自方法元数据，length 来自指令/affiliate，必要时用无原型描述符恢复。

类的构造器和成员沿用创建点的词法环境与模块状态，可以共享已验证的外层绑定。尚未初始化的外层捕获沿用上述延迟读取证明。未验证的 super 协议、class literal 内的访问器、动态 computed/private 协议继续拒绝。Sendable 的限制见下文。静态 name/length/prototype、实例 constructor 和同侧重复 literal key 因特殊布局暂不接受。未支持的成员不会被丢弃。sidecar 的 `classes` 记录定义者、创建偏移、构造器、`derived`、实例/静态成员数及捕获环境。展开类仍受统一递归深度、实例数和指令预算约束。

类自身槽位支持一个受限的创建后提交证明：`defineclasswithbuffer` 成功后最多检查 32 条指令，只经过本地寄存器复制和 nop，并将精确的新类对象写入当前方法所拥有的词法槽。窗口中不能有调用、属性访问、跳转、其他发布或环境变更，也不能从其他普通/异常路径进入。只给该类构造器和成员使用的 capture 副本标记这一槽可用；父函数的真实状态和 `stlexvar` 位置不变，创建失败时不会执行初始化。读取仍引用共享绑定，后续重赋值可见；其他槽位、普通闭包及上下文索引不因此获得未来初始化假设。`classes[].self_bindings` 记录 owner、环境分配偏移、slot 和真实初始化偏移。

派生构造器使用原生 `super(...)` 和 `new.target`。对前向控制流，验证父构造器实参、重复调用检查、接收者绑定和返回值。在终止块汇合时，各条路径上的接收者必须分别对应当时的 `this`。部分分支未调用 `super()` 的情况保留原生 `return this` 检查。构造器仅移除已验证的末尾检查和原样重抛。完成接收者绑定后，可以保留用户捕获和迭代器清理。异常边继承局部寄存器并替换累加器，循环入口只保留各轮不变的接收者别名。

`callruntime.supercallforwardallargs` 直接转发原始实参。恢复时使用私有迭代对象，依赖标准 `Symbol.iterator`。显式 `supercallspread` 需要原始构造器和可证明的实参数组，并保留该数组的迭代行为。IR 中的 `SuperSpread` 记录参数来源，调用索引保留对应指令位置。传入 `super()` 的箭头函数可以在接收者初始化前创建。它读到的 `this` 由实际调用时点决定，只有验证闭包传递、槽位发布和读取检查后才恢复。

直接定义在类和对象字面量内的方法使用原生 `super`。对随后通过 `definemethod` 创建的方法，验证类或原型对象的来源，在创建时捕获对象身份。`SuperProperty` 在每次访问时读取当前原型，使用动态接收者，并保留严格模式下写入失败的异常。此路径依赖标准 `Object.getPrototypeOf` 和 `Reflect.get/set`。计算键要求证明为原始值，避免改变空原型与属性键转换的先后顺序。普通函数无法继承外层的 `super`。

普通函数、受支持的嵌套函数及类成员现在可以恢复受限的原生 `try/catch`。先校验异常表的指令边界、catch-all 形式及区间关系，按原始表顺序查询 first-match handler；结构化过程另行证明单入口、闭合区域、正常 continuation 与嵌套分派等价。handler 的 `code_size` 可以为 0，其执行范围由 CFG 决定。异常边独立于普通 successor，每个 ThrowSite 保留原始 PC；catch 接收抛出的原值，失败的 RHS 不提交寄存器写入，调用已发生的共享修改不回滚。

异常路径参与词法环境合流。长直线区间只在分派相同且没有额外入口时合并，保留逐条指令的异常来源。循环内部的受保护分支可以在成功、捕获后选择不同的继续位置。仅在验证了入口和两个出口后才引入局部布尔标记。只有在正常入口会丢弃传入的累加器值、分派和后续控制流都一致时，才接受空 catch 和正常路径共用的后续代码。模块初始化器也可保留普通类定义外围的作用域清理与原样重抛。只有成功路径会提交类定义结果。

对于验证过的 `finally`，完整 IR 分开记录待抛出的值和是否存在待抛异常，因而可以区分 `throw undefined` 与正常完成。简化副本仅将没有提前退出、清理顺序可证明的尾部还原为原生 `finally`。其他可恢复形态保留显式分派。允许完成标记转存后复用原寄存器，验证重抛前的副本和清理的提前出口。编译器可能在提前返回时内联清理调用。调用失败仍按原异常表分派，清理可能再次执行。只有已验证且完全不可达的备用清理区可以省略。遇到未验证的控制流、内部标记泄漏或未知指令效果时，返回诊断。

`exception_origins` 记录已结构化用户异常区域的所属方法、保护区间、处理器、潜在抛错位置和证明种类。迭代协议接管的内部处理器由循环节点的 PC 列表保留来源，原始指令图保留分派边。

`ldbigint` 在 IR 和 JSON 中以十进制字符串保存整数精度，输出原生 BigInt 字面量。支持十进制及 `0b`、`0o`、`0x` 前缀和大写变体，每个常量最多 4,096 位输入数字。负号由独立的 `neg` 指令恢复。未确认的字符串形式（含数字分隔符）保留诊断。

`tonumeric` 使用两次原生一元负号。内层只做一次 ToNumeric，外层恢复数值，保留 BigInt、负零、异常身份及失败时不提交累加器的行为。导入 TDZ 的异常时机检查覆盖已知 call/new 的隐式参数范围和后续异常边。无法证明寄存器值的等价性或不可见性时拒绝移动检查。

`callruntime.definesendableclass` 的 Hole 父类参数表示没有父类。`sendable::decode` 单独解析构造器、成员、共享字段名、类型掩码及静态标记，保留原始偏移。满足父类、共享字段、环境、名称和形参长度的验证条件时，ArkTS 模块生成带 `"use sendable"` 构造器指令的具名类。普通 ESM 不支持这种运行时语义。实例字段由类型掩码按顺序生成声明，写入留在构造器中。数值、字符串、布尔值、BigInt、null 和 undefined 可组成联合类型。泛型掩码只证明运行时类别，使用合成类型参数 `__abc_SharedType` 并保留诊断。缺少原始引用类型名称时不会猜测具体的类。共享父类须来自同基本块中的受检查模块读取，构造器沿用派生接收者验证。未支持的字段、继承和捕获模式保留结构索引与诊断。

`dynamicimport` 恢复为原生 `import(...)`，支持受保护区域、then 链和 await，保留请求字符串、原始 PC 与 Promise 拒绝行为。当前只接受同一基本块中经常量和纯复制证明的字符串：Ark 在异步任务中转换 specifier，而原生 JS import 在表达式求值时转换，未知对象不能直接等价替换。加载仍依赖原始模块上下文和兼容的加载器。空 catch 与正常出口共用纯 `returnundefined` 尾块的编译器模式也已支持。

并发函数使用原生 `"use concurrent"` 指令。IR 通过 `Concurrent` 和 `AsyncConcurrent` 区分同步及异步函数，`concurrent_origins` 保留方法、每个返回通知的位置和模块请求集合。恢复器验证通知值与返回值一致、没有其他分支进入通知序列，并核对嵌套函数使用的导入。存在未验证的外部捕获、依赖集合不匹配或缺失通知时会返回诊断。普通 ESM 和独立方法不提供并发回调语义。

async 恢复覆盖 kind 4 普通函数、kind 6 箭头函数、实例/静态类方法及受支持的 `definemethod`。异步入口可带本层环境分配、常量槽和参数快照。普通函数可在已验证的创建上下文中读取或捕获 `new.target`。多个异步对象副本必须在所有输入路径上成立，挂起和恢复之间的冗余保存依靠寄存器等值分析验证。成功恢复时可以写入普通参数，拒绝路径不能观察到未完成的写入。外层 reject handler 中经过验证的 carrier 副本记录在 `reject_carrier_copies` 中。`async_recovery` 证明唯一局部 carrier、编译器 reject 包装、每次 resolve 后的 return 及普通 await/suspend/resume/mode-check 序列。THROW 模式常量允许在参数校验、可观察操作和提前返回之后初始化，也允许比较之后复用寄存器。有界数据流证明每次读取处所有普通与异常路径上的值仍为数值 1，覆盖回边、合流、异常绕过定义和失败写入的 prestate。以原始 await PC 生成 MayThrow 的归一化指令和原生 Await AST。只删除已证明的编译器包装，保留用户 catch 的原始分派顺序。普通分支、多次 await/return 交给现有 CFG 恢复。跨 catch 分派的 await、可观察的 resume 临时寄存器、可被异常边跳过的模式常量初始化、carrier 逃逸和未知 suspend/resume 变体仍拒绝。O0/O2 编译器样本与 Node 原源码行为比较覆盖 Promise adoption、微任务顺序、thenable 和异常身份。没有进行 Ark VM 差分执行。`async_origins.await_offsets` 和 `recovered_async_awaits` 记录已验证的 await 位置与数量。

同步 `for…of` 可以包含 `await`、嵌套迭代和局部异常处理。验证器跟踪 `next` 缓存、结束标志、活跃寄存器和异常快照，并对提前退出分别检查缺少 `return`、读取失败、调用抛错、返回对象和返回原始值五条路径。对于带有局部捕获的循环，只有在每条继续路径上都能恢复迭代器状态时，才允许处理器复用其寄存器。嵌套返回按从内到外的顺序验证最多三层关闭，检查关闭出错时尚未处理的外层状态。自然耗尽和提前退出可以保留不同的后继块。

固定长度的数组解构在 IR 中表示为 `Stmt::Destructure`，保留一次求值、逐项赋值、提前耗尽及关闭行为。验证范围为 1 到 12 次取值。异常边考虑部分目标已经完成写入的情形。含未证实的默认值、剩余收集或可观察的临时状态时保留诊断。

支持的 `for…in` 直接使用原生属性枚举，保留继承的可枚举字符串键。当前只接受单个枚举协议和获取阶段的原样重抛处理器。

普通方法的接收者寄存器被重用时，生成独立的局部变量保存初值。派生构造器和箭头函数使用各自的接收者证明。类方法中创建的箭头函数只有在所属类与捕获的接收者槽都可确认时才能恢复 `super`。


2026-10-19 五类失败回归：同一商业 HAP 的 24,039 个 record 中，Ark 模块完整恢复从 7,776 增至 11,388（+3,612），原有成功项无退回失败；全部 11,388 份源码通过 es2abc 编译。标准 ESM 扫描成功数从 4,470 增至 5,971（+1,501，默认仅落盘 20 个样例）。五个报告错误的代表模块均完整输出并通过编译；这不表示这些错误类别的所有变体均已支持。327 个 Rust 测试串行通过，5 个原有测试忽略，Clippy 和格式检查通过。一次默认并发测试触发服务端已有临时缓存 NotFound 竞态，详见回归报告。合成 O0/O2 样本做了 Node 原源码行为比较，尚无 Ark VM 差分执行。


2026-10-20 构造器转发与嵌套数组回归：同一 HAP 的 Ark 模块完整恢复从 11,388 增至 12,725（+1,337），原有 11,388 份成功源码逐份相同，全部 12,725 份输出通过 es2abc 编译。报告的转发构造器所属模块已完整恢复；`stownbyindex at 0x241` 已通过，但其所属模块继续遇到 `unsupported_capture_initialization`，尚无完整源码输出。365 个 Rust 测试串行通过、5 个忽略，Clippy/格式检查通过。详情见回归报告。

2026-10-20 延迟捕获与动态导入回归：同一 HAP 的完整 Ark 模块从 12,725 增至 13,057（+332），原先成功模块无回退；新增成功按旧首个错误分为延迟捕获 297、dynamicimport 17、共享空 catch 出口 18。全部 13,057 份输出通过 es2abc 编译，并额外验证两个新增模块的完整 `.mjs` 输出。375 个 Rust 测试串行通过、5 个忽略，Clippy/格式检查通过。报告的 passport 模块原捕获错误已消除，下一阻塞是 `0xf3e0a5 unsupported_derived_control_flow`；ScheduleService 的 `0x9c1873` 已单独恢复并编译，整模块下一阻塞是 `0x9c164c tonumeric at 0x44`。这两个目标尚不计入完整模块成功数。详情见延迟捕获与动态导入报告。

2026-10-20 构造器分支、await 常量复用与 ToNumeric 回归：完整 Ark 模块从 13,057 增至 15,491（+2,434），原有 13,057 份成功源码逐份相同；全部 15,491 份输出通过 es2abc 编译。新增成功按旧首个错误分为构造器分支 2,040、ToNumeric 279、其他受支持 super 协议 82、await 常量复用 29、导入 TDZ 4。ScheduleService、RSA base_core 与 AgreementComponent 三个报告模块已完整恢复；passport 原构造器错误已消除，但后续 `0xf3e671` 的 async/finally carrier 别名与 completion 协议仍明确拒绝。另验证三个新增非 lazy 模块的完整 `.mjs` 输出。388 项 Rust 测试串行通过、5 项忽略，Clippy/格式检查通过；未执行 Ark VM 或私有应用。详情见本轮回归报告。

2026-10-26 晚初始化 await 常量与异常结构回归：完整 Ark 模块从 15,491 增至 15,741（+250），原先成功模块无回退；14,558 份原成功源码逐份相同，933 份因更完整的控制流结构化发生变化。全部 15,741 份输出通过显式 API 18 的 es2abc 编译；当前 SDK 默认 ABC 24，因此新增夹具也固定 API 18 / ABC 13.0.1.0。IDPLandingLinkHandler 的 `0xf005b0` 已完整恢复。新增成功按旧首个错误分为 await 常量判定 63、区域结构化 184、多正常出口续接点 3。正常出口可汇合而 catch 提前终止时，仍需满足完整所有权及异常分派证明；短路共享尾链仅允许前向无分支且每块最多复制两次。Sendable 类只修复误导诊断，仍不支持共享类源码输出。391 项 Rust 测试通过、5 项忽略，Clippy/格式检查通过。详情见回归报告。

尚未验证的 opcode、异常区域和活跃隐藏参数会产生明确错误，包含方法、指令名和偏移，不输出伪运行时辅助函数或空实现。暂不做 minify：压缩不能代替语义恢复。

字符串目前拒绝未配对 UTF-16 surrogate，不会静默替换；支持 NUL 和配对 surrogate。打开时不强制扫描校验 ABC Adler-32；浏览 API/Web 可显式分块校验。输入有大小/计数限制：单 ABC 512 MiB、方法总数 100 万、单方法解码 100 万条指令、CFG 4,096 块、寄存器帧 65,536 槽，以及按输入大小 4 倍计费的解析分配预算。超过限制会显式报错；这些是工程限制，不是 ABC 格式上限。

## 扫描报告与真实包结果

`summary.json`（schema 2）包含文件 SHA-256、ABC 版本、各阶段计数、流水线首先报告的失败原因分布、opcode 频次和样本路径。新增带 import、词法环境、常量缓冲区及闭包的成功方法计数，这些分类允许重叠。`recovered_nested_functions` 是成功输出中展开的 definefunc、definemethod 和对象字面量方法实例数，可能重复，不计入方法覆盖率分子。`emitted_with_method_creations` 统计含 definemethod 的成功输出，`recovered_method_creations` 是其中的展开实例数；二者均不能作为完整模块数额外相加。`emitted_with_class_self_captures` 统计含类自身槽位证明的成功输出，`recovered_class_self_bindings` 统计其中的证明实例；它们可能包含原先已成功的模块，不能作为完整模块新增数。`emitted_with_classes` 标记含已恢复类的成功输出，`recovered_class_instances` 计数展开的类定义实例，同样不能额外计入方法或模块覆盖率。类的构造器及 literal 成员记录在 sidecar 的 `classes` 中，单独于 `closures`。`emitted_with_derived_classes` 和 `recovered_derived_class_instances` 分别统计含派生类的成功输出和其中展开的派生类实例，是原类计数的子集。`emitted_with_exception_regions` 统计包含已恢复 catch 的成功输出，`recovered_catch_regions` 统计其中的 catch 实例（包含嵌套展开），不能加入覆盖率分子。`abc-N/methods.jsonl` 逐条记录所有扫描方法的结果。损坏或不支持版本的 ABC 单独报告，仍继续处理 HAP 中其他条目。

`complete` 表示是否扫描了全部条目。生成失败的记录保留诊断。`scan` 正常写出含失败项的报告时退出码为 0，读取容器或写入报告失败时返回非零。`decompile` 对不支持的方法直接返回非零。`--limit N` 分别限制每个 ABC 扫描的方法数或记录数，并如实标记扫描是否完整。

`scan-modules` 在 `abc-N/modules.jsonl` 保存逐条结果。汇总的各项计数只覆盖实际扫描的记录，`records_total` 给出 ABC 中的全部记录数。

| 汇总字段 | 逐条字段 | 含义 |
| --- | --- | --- |
| `records_scanned` | 每行 | 包括 JSON、没有方法代码和未成功恢复的记录 |
| `records_with_code` | `has_code` | 至少一个所属方法带有 Code，即使缺少入口或入口重名也计入 |
| `records_with_entry_code` | `has_entry_code` | 存在唯一且带 Code 的 `func_main_0`，包括入口存在但仍无法恢复的记录 |
| `emitted` | `status == "emitted"` | 通过对应格式校验的完整模块，单方法片段和上下文不计入 |
| `module_files_written` | `source_file` | 已保存的 `.mjs`、`.ts` 或 `.cjs` 文件数，使用 `--emit-all` 时等于 `emitted` |

比较不同版本时保留全部记录的覆盖率。另用 `emitted / records_with_entry_code` 观察带代码入口的恢复率，分母为零时该比例无定义。入口存在只说明字节码结构，不保证入口有效或受支持。`emitted_with_initializer_control_flow` 和 `emitted_with_initializer_exception_regions` 分别统计根初始化器有多基本块和有 catch 的成功模块，不含子函数。

2026-09-24，用户提供的商业 HAP 中 `ets/modules.abc`（209,854,312 字节、版本 13.0.1.0）：

| 指标 | 结果 |
| --- | ---: |
| 方法总数 / 已扫描 / 已解码 | 449,617 |
| 已解码指令 | 25,018,866 |
| 指令解码失败 | 0 |
| 成功生成并经 Oxc 校验的方法 | 208,092（46.28%） |
| 比 0.2.0 新增 / 旧成功方法回退 | 10,292 / 0 |
| 根方法直线/结构化分支 | 178,384 |
| 根方法状态机 | 29,708 |
| 含真实 import 的成功方法 | 42,524 |
| 含常量缓冲区的成功方法 | 3,417 |
| 含词法环境分配的成功方法 | 5,701 |
| 含恢复闭包的成功方法 | 10,292 |
| 展开的子函数实例 / 不重复子方法 ID | 16,605 / 16,475 |
| 语义恢复未支持 | 241,525 |
| Oxc 校验失败 | 0 |

相对 0.2.0 的 43.99%，方法覆盖率提高 2.29 个百分点。单独扫描的子方法可能缺少外层环境而被拒绝；从其定义父函数恢复时可以成功。因此展开子函数实例不会再次计入根方法覆盖率。

真实包的一个捕获 `this` 并返回箭头函数的方法已通过 Node 执行检查：不同父调用的接收者互相独立，`.call` 不覆盖捕获值，函数 name/length 和不可构造性符合预期。方法覆盖率不等于代码量覆盖率，也不等于与原程序等价；没有进行全包 Ark VM 差分执行。

第三阶段聚合数据见内部回归记录，历史报告保持不变。HAP、原始 ABC、逐方法报告和真实源码输出保留在仓库外，不作为测试 fixture 提交。

## 验证与后续实现

```sh
cargo test --workspace --locked --manifest-path rust/Cargo.toml
cargo clippy --workspace --locked --manifest-path rust/Cargo.toml --all-targets -- -D warnings
cargo fmt --manifest-path rust/Cargo.toml --check

# 可选的真实 ABC 解码回归；默认测试不需要下载私有 HAP
ABC_TEST_FILE=/path/to/modules.abc cargo test --locked --release \
  --manifest-path rust/Cargo.toml parses_and_decodes_external_abc -- --ignored --nocapture
```

Node 执行测试验证合成 ABC 的算术、分支边界、BigInt 转换、循环、receiver/getter、字面量、词法槽位、父子/兄弟闭包共享写入、跨调用独立性、多层捕获、普通/箭头构造行为、name/length，以及根/子函数的 live import/namespace/未初始化模块读取。ESM 测试通过 Node 的 `--experimental-vm-modules` 执行真实链接，不用字符串替换 import 来模拟绑定。缺少 Node 会明确失败，`ABCDE_NODE` 可选择可执行文件。CLI 测试还覆盖 HAP、多条目部分失败、JSONL 计数、已有文件保护和参数错误。

第四阶段测试还覆盖属性描述符、Proxy/继承 setter、符号键、ACC、描述符原型污染、模块别名共享写入、初始化 TDZ、早期回调、未读取导入的链接错误和模块 CLI。共 111 项测试通过，Clippy 和格式检查通过；独立规格复审及正确性审查通过。两个外部样本探针默认忽略，由真实 HAP 全量扫描和执行检查补充。

## 第四阶段结果（2026-10-15）

同一 HAP 和 ABC 的 SHA-256 与第三阶段完全一致。用保留的 0.3.0 可执行文件重跑基线，逐条比较全部方法结果：

| 指标 | 结果 |
| --- | ---: |
| 全量方法 / 指令 | 449,617 / 25,018,866 |
| 成功方法 | 227,778（50.66%） |
| 相比第三阶段新增 / 旧成功方法回退 | 19,686 / 0 |
| 含属性定义 / 含闭包的成功方法 | 19,686 / 16,926 |
| 解码失败 / Oxc 校验失败 | 0 / 0 |
| 全量扫描 record / 成功 ESM 恢复 | 25,607 / 1,534 |
| 含闭包 / 含依赖的成功模块 | 562 / 1,005 |
| 模块恢复明确拒绝 / Oxc 校验失败 | 24,073 / 0 |

方法统计和模块统计独立，不能相加；record 分母包含非 ESM record。覆盖率提高 4.38 个百分点，不代表语义等价率。真实 HAP 中一个导出普通函数的模块已被 Node 导入并调用，验证构造结果、调用间独立性、name/length 与错误构造参数行为。尚未进行全包 Ark VM 差分执行。

聚合报告与当前源码哈希：内部回归记录（未随仓库分发）。私有 HAP、ABC、逐条扫描及生成源码仍保留在仓库外。

## 第五阶段结果（2026-10-15）

与第四阶段使用完全相同的 HAP 和 ABC，并逐 ID 比较全部方法及 record：

| 指标 | 第四阶段 | 第五阶段 |
| --- | ---: | ---: |
| 成功方法 / 全部 449,617 个方法 | 227,778 | 227,910 |
| 成功模块 / 全部 25,607 个 record | 1,534 | 4,085 |
| 含恢复类的成功模块 | 0 | 2,551 |
| 成功模块中展开的类实例 | 0 | 2,847 |
| 旧成功方法 / 模块回退 | — | 0 / 0 |
| 方法 / 模块 Oxc 校验失败 | 0 / 0 | 0 / 0 |

本阶段主要收益发生在模块上下文：类的成员访问模块状态时，单方法模式仍缺少该上下文，因此两种覆盖率不应混用或相加。实际 HAP 中一个四参数矩形类已通过 Node 检查字段初始化、两个 prototype 方法、独立实例、描述符、name/length 和构造限制；另一个工具类验证了静态方法、receiver 调用及返回值身份。

122 项测试通过（新增 11 项类测试），Clippy、格式检查、独立规格与正确性审查均通过。两个外部样本探针默认忽略，由全量真实包扫描补充。

聚合数据、验收结果和源码哈希见内部回归记录。真实类的执行验证并非全包 Ark VM 差分等价证明。

## 第六阶段结果（2026-10-15）

继续使用 SHA-256 完全一致的 HAP/ABC，逐方法 offset 与 record 名对比第五阶段：

| 指标 | 第五阶段 | 第六阶段 |
| --- | ---: | ---: |
| 成功方法 / 全部 449,617 个方法 | 227,910 | 227,914 |
| 成功模块 / 全部 25,607 个 record | 4,085 | 4,517 |
| 含派生类的成功模块 | 0 | 426 |
| 成功模块中展开的派生类实例 | 0 | 480 |
| 旧成功方法 / 模块回退 | — | 0 / 0 |
| 方法 / 模块 Oxc 校验失败 | 0 / 0 | 0 / 0 |

新增 432 个模块，其中 426 个包含派生类；另 6 个主要受益于类上下文的 `new.target` 恢复。方法与模块统计仍是独立口径，不可相加。支持范围见上方派生构造器、super 属性和异常表说明。

真实 HAP 中两个继承 Error 的类已通过 Node 执行：一个优化后的构造器验证消息、name、继承链及再次派生；另一个包含编译器生成的检查/重抛异常表，验证参数字段、原型方法、借用 receiver、描述符和调用限制。此验证不代表全包 Ark VM 差分等价。

132 项测试通过（本阶段新增 10 项测试），Clippy denied-warnings、格式检查、独立规格/正确性审查和同 HAP 全量回归通过。两个外部样本探针默认忽略，由真实包全量扫描补充。

聚合结果与源码哈希见内部回归记录。私有输入、逐条报告和源码仍保留在仓库外。

## 第七阶段 A 结果（2026-10-16）

Rust 0.7.0 使用同一 HAP/ABC，并逐 ID 比较第六阶段全部 449,617 个方法和 25,607 个 record：

| 指标 | 第六阶段 | 7A |
| --- | ---: | ---: |
| 成功方法 | 227,914 | 228,541（+627） |
| 成功模块 | 4,517 | 4,569（+52） |
| 含恢复 catch 的成功方法 / 模块 | 0 / 0 | 626 / 52 |
| 成功输出中 catch 实例（方法 / 模块口径） | 0 / 0 | 698 / 75 |
| 旧成功方法 / 模块回退 | — | 0 / 0 |
| 方法 / 模块 Oxc 校验失败 | 0 / 0 | 0 / 0 |

新增成功方法中，556 个本身带异常表，其余受益于展开的子函数。一个没有可能抛错操作的区域无需输出 catch，因此新增方法数与含 catch 的成功方法数不同。根方法的 `state_machine` 只描述根 CFG；根函数没有异常表时，仍可能使用普通状态机并包含已恢复 catch 的子函数。各口径不能相加。

154 项测试通过（比第六阶段增加 22 项），2 个既有外部样本探针默认忽略。Clippy denied-warnings、格式检查、独立规格及正确性复审均通过。8 个真实 HAP 方法执行验证通过：7 个单层 catch 覆盖 URI 解码、JSON 回退、getter/callback 异常、动态 this 和成功标志；1 个两层 catch 方法用合成 ESM 依赖验证内层回退与外层异常。真实 finally 样例仍明确拒绝。

余下异常方法按指令形态盘点：当时 8,152 个带 async 入口的方法全部未恢复（无 await 支持见后续 7B1 回归）；139 个匹配已观察 finally 模式的方法全部未恢复；其他异常方法仍有 22,063 个失败。分类仅用于下一阶段选样，不是源码结构证明，其他类别也可能包含未识别的 finally。try 内的类定义、未恢复的外层环境、super 协议、未知 opcode 和模块初始化 CFG 仍限制覆盖。

异常分析额外限制为 512 个 region、100 万次表项与指令组合检查、4,096 个 ThrowSite，以及结构化器的 512 个块；超过预算明确拒绝。导入值的 TDZ 检查在异常方法中要求相邻且具有同一有效 handler。已支持类成员中的 catch，不代表已经支持在 try 内定义类。

聚合结果、剩余失败分布和源码哈希见 7A 验证报告。私有输入、逐条报告与生成源码保留在仓库外；Node 执行样例不代表全包 Ark VM 等价证明。

后续异步工作仍按 异常与异步恢复方案 推进：

1. 7B1 已实现：kind 4 直线无 await 函数及类方法，证明 enter/resolve/reject 协议并生成原生 async。下一步扩展可证明的分支。
2. 7B2：单 await，再推进多 await/分支，验证拒绝分派和共享绑定；建立匹配 Ark VM 的调度差分验证。
3. 7C/7D：completion 与 finally，再组合 async/finally、类及闭包。模块初始化 CFG、try 内类定义与更复杂的 super 协议继续单独验证。

## 第八阶段：全包上下文索引（2026-10-16）

Rust 0.8.0 将上下文发现从完整函数生成中分离，使用同一 HAP/ABC 全量验证：

| 指标 | 结果 |
| --- | ---: |
| 遍历方法 / record | 449,617 / 25,607 |
| 函数创建关系 / 不重复被引用方法 | 424,153 / 424,037 |
| 已验证普通类归属关系 | 154,776 |
| 保留的创建上下文 / 含捕获环境的上下文 | 71,522 / 9,279 |
| 已解析 ModuleRecord | 25,435 |
| 普通导入 / namespace 导入条目 | 133,355 / 7,473 |
| 本地导出别名条目 / 实际槽位 | 49,548 / 49,542 |
| 结构、上下文或诊断预算截断 | 0 |
| 原有成功方法 / 成功模块 | 228,541 / 4,569 |
| 相比 0.7.0 方法 / 模块状态变化 | 0 / 0 |

本阶段历史统计中的创建关系包含 `definefunc`、`definemethod`、普通/sendable 类及对象 literal 中的方法引用。普通类成员按已验证的 literal 布局区分构造器、实例和静态成员。sendable、对象方法等未建模协议保留引用，不冒充可用函数上下文。创建上下文也包含模块入口和仍需类装配的成员，**71,522 不是额外成功反编译的方法数**。在已验证模块入口下尚未证明可用的路径保留诊断。本次并未自动生成整个包的源码。

真实包验证找到一个 getter 子函数：它和父函数在单方法模式中均缺少外层词法环境；即使给父函数提供已证明上下文，父函数仍因另一个子函数的捕获初始化问题而生成失败。索引可以直接恢复该 getter 的 IR，只要求一个共享外层词法绑定。通过原生 AST 将真实子函数 IR 嵌入合成外层工厂后，Node 验证对象身份、后续共享写入及多次创建的隔离。此测试没有恢复或执行原父函数，也不是全包 Ark VM 差分等价证明。

181 项测试通过，2 个既有外部样本探针默认忽略；Clippy、格式检查、独立规格及正确性复审通过。复审增加了带 TDZ guard 的不安全模块写入和跨 record writer 回归，避免未分析的子函数留下错误捕获证明。`module_state_proven` 区分真正尚未初始化的模块槽与已失效的共享状态证明；后者不能借助 guard 绕过拒绝。

上下文索引限额为 100 万条关系、50 万个上下文、5,000 万次指令状态转移、400 万个同时保留的捕获事实和 50 万条诊断；每个方法最多 32 条创建路径，路径深度最多 16。单方法分析另有 100 万状态事实预算。逐模块完成共享写入校验后，释放被撤销的捕获事实，已遍历的路径数和指令数仍计入全局预算。导出槽布局由同一模块的创建点共享，初始化状态逐个保存。路径截断只撤销相关模块的证明，诊断截断不扩散到无关模块。`structural_truncated` 和 `diagnostics_truncated` 单独记录，所有截断会使总体 `complete` 为 false。

聚合结果与源码哈希见上下文索引验证报告。私有逐条索引、真实 IR、测试工厂和原始包保存在仓库外。下一阶段可以让模块/类装配批量消费该索引，优先补充 `definemethod` 及类内创建点的效果证明，再逐步放宽目前按模块撤销共享状态证明的保守策略。

## 第九阶段：以完整模块文件为验收标准（2026-10-16）

本阶段优先恢复模块初始化器的分支和异常控制流，保持真实首次赋值位置、TDZ、导出活绑定及完整子函数/类检查。同一 HAP 的 SHA-256 不变，使用 `scan-modules --emit-all`，逐 record 与 0.8.0 比较，并核对每个成功项的 `.mjs` 和 IR 文件。

| 指标 | 0.8.0 | 0.9.0 |
| --- | ---: | ---: |
| 完整恢复模块 / 全部 record | 4,569 / 25,607 | 6,482 / 25,607 |
| 完整模块覆盖率 | 17.84% | 25.31% |
| 新增完整模块 / 旧成功模块回退 | — | 1,913 / 0 |
| 本轮实际落盘且逐项核验的 `.mjs` | — | 6,482 |
| 含初始化器控制流的成功模块 | 0 | 1,913 |
| 含初始化器 catch 的成功模块 | 0 | 21 |
| 全量方法回归：成功方法 | 228,541 | 228,545 |
| 旧成功方法回退 / Oxc 校验失败 | — | 0 / 0 |

完整模块数增长 41.87%。其中 1,892 个此前被初始化器直线限制挡住，21 个此前被受保护的类定义效果检查挡住；统计以最终完整模块成功为准，不将上下文索引或展开的子方法实例加入分子。record 分母仍包含非 ESM record。

193 项测试通过，两个外部探针默认忽略；Clippy、格式检查、独立规格和正确性审查均通过。3 个新增真实模块已原样通过 Node `SourceTextModule` 加载和执行，覆盖数值枚举双向映射、分支合流后的类导出/构造器默认参数，以及清理重抛区域中的类与 namespace 合并。执行未替换源码、未注入模拟依赖或额外全局变量；这不是全包 Ark VM 差分证明。

当前首要失败仍包括 5,847 个依赖未验证 record、4,478 个异常 CFG 首失败（其中大量为 `definemethod` 的受保护效果尚未证明）、1,908 个 own-property receiver 未证明，以及类体中的 super/派生构造器/捕获限制。下一阶段优先恢复 `definemethod` 的方法创建、home object 和捕获协议，再用完整模块净增数判断收益；不会通过忽略依赖或省略类成员提高成功数。

模块已完整生成不代表其全部依赖也能恢复，运行仍可能需要原平台环境和 loader；本阶段输出 JavaScript，未声称还原已擦除的 TypeScript 类型。聚合结果、测试记录和源码哈希见完整模块报告。私有 HAP、逐 record 明细和全部生成文件继续留在仓库外。

## 第十阶段：普通方法创建与静态初始化（2026-10-16）

`definemethod` 已接入完整递归恢复链路，使用原生不可构造的方法函数，并在创建点验证对象来源、词法捕获和模块状态。源码证明使用序列化的 FunctionKind 0 与 opcode 角色，不混用 Ark 运行时枚举；本阶段未启用访问器安装或 super home-object 替代协议。

| 同一 HAP 指标 | 0.9.0 | 0.10.0 |
| --- | ---: | ---: |
| 完整模块文件 / 全部 record | 6,482 / 25,607 | 6,814 / 25,607 |
| 完整模块覆盖率 | 25.31% | 26.61% |
| 新增完整模块 / 旧成功模块回退 | — | 332 / 0 |
| 含恢复方法创建的完整模块 | 0 | 332 |
| 上述模块中的方法创建实例 | 0 | 429 |
| 方法级回归成功数 | 228,545 | 228,554 |
| 旧成功方法回退 / Oxc 校验失败 | — | 0 / 0 |

完整模块数增加 5.12%，全部 6,814 个 `.mjs` 及对应 IR 已逐项核验。候选分析发现 2,499 个被 definemethod 挡住的模块仅创建静态初始化方法，实际完成 332 个；候选数不是成功数，其余仍受类捕获、函数体和依赖等限制。新增中 290 个此前首先报 unsupported instruction，37 个报异常 CFG，5 个报嵌套函数体失败。

201 项测试通过、两个外部探针默认忽略，Clippy、格式检查及独立规格和正确性审查均通过。新增测试覆盖两种指令宽度、动态 this/arguments、不可构造性、name/length 描述符、共享捕获和模块写入、异常前状态、清理重抛、非法 home/方法种类/隐藏参数/引用和未支持子体。3 个新增真实模块原样通过 Node 执行，验证静态字段描述符、捕获的类读取已写静态字段，以及静态初始化中构造自身的单例和不同模块执行间的身份独立；未注入模拟依赖或额外全局变量。

新的首失败分布中，类体捕获初始化未证明为 2,308 个 record，未知 home object 为 1,862 个。后续应优先研究类自引用和延迟初始化捕获，再单独恢复 getter/setter 安装所需的名称前缀、属性描述符及键转换语义。计数仍以完整模块文件为准，不将 429 个方法创建实例重复加入覆盖率。上下文发现命令继续保守拒绝未证明的 method 协议，不因模块生成支持而扩大上下文证明范围。

聚合数据和源码哈希见普通方法创建报告。本轮没有恢复 TypeScript 类型，也未进行全包 Ark VM 差分执行。

## 第十一阶段：类自引用捕获（2026-10-19）

支持类创建后立即写入自身词法槽位的模式。证明窗口最多 32 条指令，只允许本地寄存器复制和 nop，要求最终写入的是同一个新建类、目标是当前方法拥有的未初始化槽位，且窗口没有其他控制流入口。调用、属性访问、逃逸、分支、返回、环境变化及异常入口均终止证明；环境分配处的普通或异常循环也会拒绝。

该证明只提供给此类的构造器和成员，实际槽位写入仍发生在原指令位置。构造器/成员内的嵌套闭包可继续使用共享绑定，后续重新赋值仍可见。普通闭包、其他未初始化槽位和通用上下文发现保持原有检查；继承创建失败时不会提前初始化槽位。

| 同一 HAP 指标 | 0.10.0 | 0.11.0 |
| --- | ---: | ---: |
| 完整模块文件 / 全部 record | 6,814 / 25,607 | 8,774 / 25,607 |
| 完整模块覆盖率 | 26.61% | 34.26% |
| 新增完整模块 / 旧成功模块回退 | — | 1,960 / 0 |
| 本轮实际落盘且核验的 `.mjs` 及配套 IR | — | 8,774 |
| 含类自引用证明的成功模块 / 证明实例 | — | 2,018 / 2,095 |
| 方法级回归成功数 | 228,554 | 228,558 |
| 旧成功方法回退 / Oxc 校验失败 | — | 0 / 0 |

完整模块数增加 28.76%。2,018 个带证明的模块中包括 58 个此前已经成功的模块，因此证明实例和带证明的模块数都不等于新增完整模块数。类体捕获初始化的直接首失败从 2,308 降至 96；一个表面上符合立即写入模式、实际读取另一个外层未初始化槽位的真实负例仍被拒绝。

211 项测试通过、两个外部探针默认忽略，Clippy、格式检查及独立规格和正确性审查通过。新增测试覆盖构造器/实例与静态方法/嵌套闭包的类自引用、递归构造、共享重绑定、多次调用的环境独立、继承创建失败、别名与宽指令，以及提前返回等证明边界。3 个新增真实模块原样执行通过，共加载 5 次，验证静态工厂构造自身、静态状态共享修改、独立模块环境、属性读取顺序和异常身份；未改写源码或模拟依赖/全局变量。

当前主要首失败为依赖未验证 5,847、异常控制流 2,167、方法 home object 未证明 1,862、类体 super 协议 1,598、内部值 1,312，以及派生控制流等限制。下一阶段宜按完整模块收益继续拆分 home object / getter-setter 安装和异常控制流；通用延迟捕获仍需要独立的时序证明。

聚合数据和源码哈希见类自引用捕获报告。全部生成文件及逐项明细保存在仓库外。完整模块输出不保证其所有依赖均可恢复或脱离原平台运行；未恢复原始 TypeScript 类型，也未进行全包 Ark VM 差分执行。


## 第十二阶段：无 await 的 async 模块恢复（2026-10-19）

kind 4 普通函数、实例/静态类方法和受支持的 `definemethod` 接入同一协议证明，生成原生 async AST。仅接受直线业务体、唯一局部 carrier 和单个编译器 reject 包装；异常原值、Promise adoption、不可构造性、动态 this、name/length 以及共享捕获继续验证。await、分支、用户 catch、async arrow/concurrent/sendable 和异步构造器仍拒绝。

| 同一真实 ABC 指标 | 本轮之前 | 7B1 |
| --- | ---: | ---: |
| 完整模块文件 / record | 9,564 / 25,607 | 9,602 / 25,607 |
| 新增完整模块 / 旧成功模块回退 | — | 38 / 0 |
| 带 async 的完整模块 / 展开实例 | 0 / 0 | 38 / 69 |
| 已恢复 await | 0 | 0 |
| 旧成功模块源码逐字节一致 | — | 9,564 |

这里的 baseline 包含此前依赖检查降为警告等已有工作树改动，因此不与上一阶段的 8,774 直接归因比较。全部 9,602 个 `.mjs` 和配套 IR 实际落盘，输出均通过 Oxc 校验；不把单独方法片段计为完整模块。

295 项工作区测试通过、5 项已有测试忽略；Clippy、格式检查、规格和代码审查通过。三份新增的零导入真实模块执行通过，分别验证普通 async 函数、实例方法和调用另一个对象方法的异步包装；后者使用构造参数传入受控对象验证返回、抛错、getter 抛错与 thenable 时序，没有模拟模块依赖。

本机 DevEco 的 es2abc（ABC 13.0.1.0）以 O0/O2 编译源级 fixture，再反编译完整模块，并在 Node 中对照原 JS 执行。可复用命令如下（输出目录须不存在）：

```sh
python3 validation/probes/async_roundtrip.py /path/to/es2abc target/debug/abcde /tmp/new-async-roundtrip
node validation/probes/async_real_modules.cjs /tmp/abcde-async-7b1-modules-final/abc-0
```

编译器哈希、参数、真实样本回归和限制见 7B1 报告。这是 Node 中的源码行为对照，未进行 Ark VM 差分；不代表原始 TS 类型或整个 HAP 运行环境已还原。


### Lazy 模块恢复回归（2026-10-19）

使用 `commercial-sample.hap` 全量扫描 24,039 个 record：普通 ESM 成功 4,470（原 3,555，新增 915）；Ark 格式成功 7,776（新增 4,221，其中自身 lazy 模块 3,306）。两种格式的结果不能相加。净新增由依赖 lazy 检查拆分 911、自身 lazy 支持 3,306、TDZ 安全复制证明 4 组成。原先 3,555 个成功模块无退化，源码逐字节一致。

实际写出的 7,776 份 Ark 源码全部通过 es2abc 编译。O0/O2 编译器往返验证 4/4 通过；Rust 测试 308 通过（5 项可选私有样本测试跳过），Clippy、fmt、前端构建通过。编译通过不代表已经验证依赖链接或 Ark VM 运行时等价。

详情和复现命令见内部回归记录，设计及边界见内部回归记录。

## 完整源码与简化源码

`module` 和 `decompile` 默认输出完整源码，可用 `--view simplified` 选择简化源码。两种视图的 `--ir` 都保留简化前的 IR。`DecompiledModule::simplified_source()` 和 `Decompiled::simplified_source()` 在 IR 副本上独立生成和校验简化结果。网页模块、方法各自保存显示选择，切换不再请求服务，复制使用当前内容。简化失败仅显示独立诊断，完整源码仍可用。

首批规则包括未被捕获的局部 acc/寄存器复制传播、死赋值与无用声明删除、相邻表达式折叠、已证明为布尔值的分支条件简化、空分支简化，以及属性访问/对象字面量键的可读写法。未使用结果的 getter、调用、lazy import 等仍执行。`__proto__` 保持计算属性。共享模块和词法绑定仍保留原有生命周期。显式接收对象、数据属性描述符和函数名称的简化条件见下文。

保存 acc 后继续使用它的模式会优先复用保存值的寄存器，例如 `acc = TokenVerifier; v1 = acc; acc = acc.verify;` 简化为 `v1 = TokenVerifier; acc = v1.verify;`。这同样适用于调用、getter 和对象字面量，保留单次求值；寄存器重写或控制流边界处会保留仍需使用的 acc 快照。两者必须都是已声明且未被捕获的局部临时变量，匿名函数/类仍保留原赋值目标以维持 `.name`。

含分支、循环、switch 和 try/catch 的作用域按到达定义和异常路径活跃性决定是否传播。直接 eval（含嵌套函数中的直接 eval）及非空 finally 仍会阻止相关改写。每个函数分别分析。

首批验证：工作区 346 项通过、5 项原有可选测试忽略；19 项针对性测试及 O0/O2 属性/async 行为对照通过；前端构建、客户端与浏览器契约测试通过。151 个真实模块样本的完整源码与改动前 emitter 逐字节一致，简化源码体积减少约 34%，acc 赋值减少约 73%。86 个无依赖样本进行隔离执行对照，79 个成功模块的导出描述符一致，7 个环境错误一致；75 份 Ark 简化源码全部通过 es2abc 编译。此结果不代表全包或 Ark VM 行为等价。

寄存器复用规则追加验证：工作区 357 项通过、5 项忽略，简化器 24 项针对性测试通过；上述真实样本的完整源码保持不变，简化源码较绑定重命名版本再减少 756 次 acc 赋值和 416 行，隔离执行对照与 Ark 编译均通过。

聚合结果见简化验证报告。`validation/probes/simplify_modules.rs` 接受 ABC、样本清单（record/format/baseline）和新输出目录，生成两种源码及体积统计；真实源码保存在仓库外。

简化视图还会优先使用 named import 的导入名及模块的导出名，例如 `import lazy { CameraRule }`、`let CameraWrapper = …; export { CameraWrapper };`。同一映射覆盖嵌套函数、类成员、lazy 读取和后续赋值。名称冲突、关键字、作用域遮蔽、直接 eval 或会改变匿名定义 `.name` 的情况保留原绑定；默认/namespace 导入及必要的多导出别名不会被擅自合并。完整源码与结构元数据仍保持原始绑定名。

## 源码 IR 与数据流分析

Rust 解码器和元数据浏览器共用 [ISA 24 快照](core/resources/isa-24.json)（`24.0.0.0`，通过 `include_str!` 内嵌进二进制）。Kotlin 工程已归档，这份 JSON 是仓库唯一维护的指令表，不依赖 Kotlin 资源目录。升级时使用 `rust/tools/update_isa.py` 从固定 commit（或校验 `--sha256`）的上游 `isa.yaml` 生成，并用 `--check` 做离线格式与结构校验；升级后需核对指令编码、浏览器展示、源码恢复与真实编译器样本。

从仓库根目录可以直接导出模块 IR。命令保留 lazy 导入，无需指定源码方言，也不会调用源码生成器。现有 `module --ir` 继续随完整源码生成附加文件。

```sh
rust/target/release/abcde module-ir rust/core/tests/fixtures/abc24/o0.abc \
  --record '&abc24&1' --out module.ir.json

cargo run --release --locked --manifest-path rust/Cargo.toml -p abcde-cli \
  --example module_quality -- sample.hap > quality.jsonl
```

`module_quality` 按 ABC 输出统计到标准错误，标准输出按成功记录保存哈希、体积、行数及文本标记计数。比较两个版本时按 ABC 和 record 的 SHA-256 对齐，分别核对成功集合与原有记录的源码摘要。扫描失败原因使用 `scan-modules --format arkts` 查看。

库中可独立恢复和查询同一份 IR，按需选择输出。

```rust
let module = abcde::module::recover_module(&abc, record, &isa)?;
let index = abcde::analysis::Index::module(&module)?;
for call in &index.calls {
    let expr = &index.expressions[call.expression.0];
    let stmt = &index.statements[expr.statement.0];
    println!("{:?} {:?} {:?}", call.kind, stmt.owner_method, stmt.offsets);
}
let full = module.emit(abcde::module::ModuleFormat::ArkTs)?;
let readable = module.simplified_source(abcde::module::ModuleFormat::ArkTs)?;
```

- `RecoveredModule::body()` 借用初始化函数主体并排除末尾隐式 return。IR 恢复仍要求模块能完成 lowering 和结构检查。只需要元数据或部分方法关系时可用 `index-contexts`。
- `ir::visit::Visitor` 与 `VisitorMut` 按结构顺序遍历。覆盖 `visit_function` 可跳过嵌套函数。类的继承表达式仍在外层求值。
- `analysis::Index` 借用模块或方法，保存函数、语句、表达式、绑定、读写引用及调用点。各 ID 是当前快照内对应表的下标。语句和表达式按各自的前序遍历编号，修改 IR 后需要重新建立索引。嵌套方法的偏移归各自的 `owner_method` 所有，空偏移表示没有独立指令位置。表达式使用所属语句的来源范围。
- `binding: null` 表示环境提供或尚未解析的引用。捕获信息表示跨函数的词法引用。根方法的 `cfg` 是指令级图。`dataflow.control` 描述 IR 中各函数的可达语句和控制流。
- `CallWithReceiver` 分开记录被调函数、接收对象和参数。`Apply` 和 `ConstructWithArray` 记录已经生成的参数数组，避免重复迭代。`DefineDataProperty` 保留对象、键、值和可枚举性。`FunctionObject` 保留函数和类的名称、长度及成员修正信息。生成器按需补齐描述符。
- `ForOf` 表示同步值迭代，`ForIn` 表示属性名枚举。二者的循环变量均标为 `Iteration`。函数的 `has_rest` 为真时，最后一个参数标为 `RestParameter`。
- `SpreadArray` 表示一次展开到私有空数组。`ArrayWithSpread` 保留已知长度的稠密前缀，`AppendSpread` 向已有数组追加展开的元素，避免再次迭代已构造的部分。`GlobalObject` 表示对当前 realm 全局对象的读取，假设标准 `globalThis` 绑定可用。简化副本还可以包含 `Conditional`。

### 分析入口与定位

| 使用场景 | CLI | Rust 入口 | 结果 |
|---|---|---|---|
| 查看整个包的静态结构 | `index-contexts` | `ContextIndex::build` | 创建路径、类和方法归属、Sendable 字段、诊断 |
| 分析单个方法 | `method-ir` | `recover_method` 和 `Index::method` | 以方法为根的 IR，可保留普通 JS 无法表示的 lazy 读取 |
| 分析完整模块 | `module-ir` | `module::recover_module` 和 `Index::module` | 初始化主体、嵌套函数、类、导入和导出绑定 |
| 分析有外层依赖的函数 | `context-ir` | `ContextIndex::lower_template` 和 `Index::template` | 指定创建路径上的函数模板，外层绑定单独声明 |

三个 IR 命令输出带分析结果的结构化报告（`"schema": 2`，按 `output_kind` 区分 `recovered_module_ir` / `recovered_method_ir` / `contextual_function_ir_template`），包含 `analysis`、`dataflow` 和 `call_origins`。这不同于 `module --ir` / `decompile --ir` 附加的旧版 sidecar（`"schema": 1`），两者不要混用 schema 号解析。`context-ir` 的 imports 只在顶层 `imports` 出现一次（与 `binding.import_index` 共用同一数组，不再重复输出 `required_imports`）。其中 `Index::function` 也适用于手工构造的 IR，单独传入函数和导入表时只提供结构信息与数据流，缺少字节码调用位置证据。分析共享原始语句和表达式，未依赖生成的源码文本。

- `analysis.statements[]` 额外包含 `kind`（IR `Stmt` 变体标签），`analysis.expressions[]` 包含 `kind`（IR `Expr` 变体标签）和 `role`（根表达式在语句中的槽位如 `target`/`value`/`condition`/`iterable`/`expression`，或非根表达式的操作数角色如 `callee`/`receiver`/`argument`/`object`/`key`）。这让 JSON 消费者无需复刻 Rust 前序遍历顺序即可辨认根槽位和节点类型；`CallSite`/`PropertyAccess` 仍提供精确的结构 ID 关系。
- `analysis.calls` 每项包含被调函数、接收对象和实参表达式 ID。已确认的原始调用带有 `invocation.method`、`invocation.pc`、`invocation.opcode`。生成的辅助调用可能没有 `invocation`。按文件摘要、所属方法和 PC 去重可以避免重复统计共享尾块或多次展开的函数。
- `analysis.properties` 保存读写方式、对象和键。自有数据属性定义额外记录 `defined_value`，普通属性赋值仍可能触发 setter。
- `dataflow.control.entries` 按函数编号，`edges` 和 `reachable` 按语句编号。`normal` 传递写入后的值，`exceptional` 保留抛错时的写入前状态。两个字段都是后继语句 ID 数组。`for…of` 和 `for…in` 的数据源只在入口读取。隐式的下一步抛错时，处理器可观察循环体已提交的写入。只有 `for…of` 的提前退出会额外考虑 IteratorClose 抛错。
- `dataflow.definitions[].uses` 给出使用某次定义的表达式 ID。`reaching[expr_id]` 给出某次读取可能来自的定义。`liveness` 区分入口、正常出口与异常出口。先查 `tracking[binding_id]`，只有 `Local` 参与局部追踪。导入、捕获、块级声明、直接 eval、嵌套更新有独立处理策略。模板中的 `OuterLexical`、`OuterReadiness` 和 `OuterModule` 属于外层环境，按 `External` 处理。
- `call_origins` 与 `analysis.calls` 一一对应。沿局部复制和属性读取回溯，`path` 从基值向外排列。动态键保留表达式 ID。遇到调用结果、无法追踪的共享绑定或复杂计算会停止。多个候选、`cycle` 和 `truncated` 都需要调用方处理。单次追踪最多访问 512 个节点、深度 48、返回 32 个候选。超出整体预算时分别检查 `dataflow_diagnostic` 和 `call_origins_diagnostic`，空缺结果不能用来证明某种行为不存在。

例如，以下查询按指令位置列出能追溯到导入的调用。属性路径只提供静态候选，需要调用方自行解释动态分派、跨函数值和业务规则。

```rust
use abcde::analysis::{Index, values::Root};

let index = Index::module(&module)?;
let values = index.values()?;
for (site, trace) in index.calls.iter().zip(values.call_origins()?) {
    let Some(op) = site.invocation else { continue };
    for source in trace.callee.origins.iter().filter(|o| o.root == Root::Import) {
        let Some(slot) = source.binding.and_then(|b| index.bindings[b.0].import_index) else {
            continue;
        };
        let import = &module.lowered.imports[slot];
        println!("{:#x}+{:#x} {} {:?} {:?} {:?} cycle={} truncated={}",
            op.method, op.pc, op.opcode, import.source, import.imported,
            source.path, trace.callee.cycle, trace.callee.truncated);
    }
    for arg in &site.arguments {
        let _origins = values.trace(*arg)?;
    }
}
```

### 简化的语义边界

复制传播只处理已初始化、未捕获且无同名遮蔽的 VM 临时变量。直线代码反向检查活跃性。分支合流时，所有到达定义必须给出同一常量或同一未修改的参数，浮点数比较区分正零和负零。局部重写后丢弃旧数据流快照。证明预算不足时跳过依赖该证明的重写。

| 输入形态 | 可以生成的结果 | 保留原写法的情况 |
|---|---|---|
| 保存一个值后读取属性 | `v1 = TokenVerifier` 后读取 `v1.verify` | 重复读取 lazy 绑定可能重新执行用户逻辑 |
| 读取方法、计算参数、显式传入接收对象 | `obj.work(makeArg())` 或 `this.work(x)` | 接收对象不同、读取有其他用途、跨越可观察求值或捕获写入 |
| 两个分支只给同一临时变量赋值 | `flag ? left() : right()` | 可能改变匿名定义名称、存在更新或多条语句 |
| 连续定义自有数据属性 | `[a(), b()]` 或 `{ value: read() }` | 数组空洞、动态键、自引用、别名逃逸、改变键顺序或 catch 能观察部分结果 |
| 函数或类的描述符修正 | `let Box = class { … }` | 推断名称或形参数量不符，或成员仍需修正 |
| 同一请求有 eager 绑定和裸导入 | 保留绑定形式 | 仅有副作用的请求仍保留，eager 和 lazy 分开处理 |
| catch 只原样重抛捕获值 | 去掉冗余的 try 和 catch，保留内部语句及来源偏移 | 含块级声明、指令字符串、直接 eval、其他处理动作或 finally |

原型 setter、getter、代理、方法提取、短路、异常前状态、参数求值顺序、异步暂停和迭代器关闭都有专门的行为测试。未验证的异常区域、异步协议和共享字段布局仍返回诊断。完整输出依赖标准 Object、Reflect、Symbol 等内建对象，使用方式见各模块的诊断信息。

### 全量回归

比较两个版本时，分别保存 `scan-modules` 报告和 `module_quality` 的 JSONL。下列脚本按 ABC 和 record 的 SHA-256 对齐两次扫描，计算新增、丢失、输出变化与首个失败原因的变化。它会拒绝不完整扫描、输入哈希不符、重复记录和两种报告中成功集合不一致的输入。`--require-no-loss` 在存在丢失记录时返回非零退出码。

```sh
python3 rust/validation/probes/compare_modules.py \
  before/scan after/scan before/quality.jsonl after/quality.jsonl --require-no-loss
python3 -B rust/validation/probes/test_compare_modules.py
```

单方法扫描用 `compare_methods.py`。脚本按输入摘要、包内 ABC 条目和摘要、方法偏移对齐，逐个 ABC 统计保留、新增、丢失和失败诊断变化。不会把方法名、源码或错误原文写到报告里。相同方法仍可生成源码时计入保留，源码是否变化要另做比较。

```sh
python3 -B rust/validation/probes/compare_methods.py before/methods after/methods --require-no-loss
rust/target/release/abcde scan sample.hap --format esm --out methods-esm
rust/target/release/abcde scan sample.hap --format arkts --out methods-arkts
python3 -B rust/validation/probes/compare_methods.py methods-esm methods-arkts --require-lazy-only
python3 -B rust/validation/probes/test_compare_methods.py
```

`--require-lazy-only` 用于比较同一版本的两种格式。它要求 ESM 下所有懒加载导入错误在 ArkTS 下均可生成源码，新增数与各 ABC 的懒加载方法数一致，其他方法的成功状态和失败诊断不变。

要判断哪些失败类别涉及较多代码，可将同一输入的两份 ArkTS 扫描结果交给 `module_impact.py`。脚本按包内条目和 ABC 摘要匹配，核对方法归属、入口和计数。它分别汇总已恢复模块、未恢复且带代码的记录和无代码记录。按首个失败原因分组时去掉外层类和闭包前缀，未知诊断归入 `other`。

```sh
python3 -B rust/validation/probes/module_impact.py report-arkts methods-arkts > impact.json
```

`methods` 统计该组记录名下的全部方法，`bytecode_bytes` 累加这些方法的 `code_size`。`standalone_non_entry_methods` 只计可单独生成源码且名称不为 `func_main_0` 的方法，`records_with_standalone_non_entry` 统计至少含一个此类方法的记录。一个模块可能存在多个恢复障碍，所属方法数不能直接当成修复首个错误后能增加的成功数。

可在仓库根目录使用自己的 ABC 或 HAP 和本地 es2abc 复现。报告目录和 IR 文件需要使用新路径。扫描默认会保存源码样本，逐条结果可能包含原始名称，应保存在本地。

```sh
rust/target/release/abcde scan-modules sample.hap --format arkts --out report-arkts
rust/target/release/abcde index-contexts sample.hap --out report-contexts
cargo run --release --locked --manifest-path rust/Cargo.toml -p abcde-cli \
  --example module_quality -- sample.hap > quality.jsonl
cargo run --release --locked --manifest-path rust/Cargo.toml -p abcde-cli \
  --example module_roundtrip -- sample.hap /path/to/es2abc 4 > differences.txt
```

`module_roundtrip` 对成功恢复的每个模块分别生成完整和简化 ArkTS 或 CommonJS，使用本地编译器的 API 18、O2 设置，逐个编译并重新解析。它比较请求顺序和阶段、导入集合、导出别名分组、间接与星号导出、并发函数的同步或异步类型与依赖集合、Sendable 成员及共享读取来源。只改变静态读取指令次数的记录单独计数。每个任务使用独立临时目录，输出仅包含记录摘要、模式、差异类别及汇总统计。此检查不执行产物。

### P0 模块恢复结果

#### 2026-12-29 Batch 10 迭代器取值与模块覆盖率

第二份样本共有 29,874 条记录。工具为其中 29,266 个模块生成了完整和简化两种源码，并完成 IR 索引、数据流和调用来源分析。40 条记录没有方法代码，其中 30 条带有 `jsonFileContent` 字段。其余 568 个模块有入口代码，但无法完整恢复。

| 样本 | 成功 / 全部记录 | 成功 / 带代码入口 | 相比 Batch 4 前新增 | 未恢复且有入口 | 无代码 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 原样本 | 23,792 / 24,039（98.97%） | 23,792 / 24,012（99.08%） | 552 | 220 | 27 |
| 第二份样本 | 29,266 / 29,874（97.96%） | 29,266 / 29,834（98.10%） | 1,323 | 568 | 40 |

两包均与 Batch 4 前的 `2d3a612` 直接比较。此前成功的模块全部保留，两种视图的源码哈希不变。`248e36d` 恢复了省略循环变量写入的 `for…of`，第二份样本新增 4 个模块和 4 个独立方法。即使循环体不用元素，迭代时仍会读取 `value`。公开 O0 和 O2 样例验证了取值抛错、循环体抛错和关闭失败时的异常优先级。`a1807f4` 增加入口统计，两份扫描共 53,913 条记录与上下文索引逐条一致。

| 样本 | 独立 ArkTS 方法 / 全部方法 | 未恢复模块中的方法 | 其中可单独恢复的非入口方法 | 简化后字节数减少 | 累加器赋值减少 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 原样本 | 233,136 / 431,549 | 10,794 | 4,128 | 57.98% | 92.06% |
| 第二份样本 | 264,449 / 541,169 | 113,402 | 38,852 | 59.15% | 91.90% |

第二份样本中，568 个有入口但未完整恢复的模块占全包方法数的 20.96%，占方法字节码总长度的 22.90%。CLI 扫描显示，其中 503 个模块至少有一个非入口方法能单独生成源码。按首个失败原因统计，Sendable 类涉及 128 个模块和 25,832 个方法，异常区域涉及 40 个模块和 22,897 个方法，控制流涉及 8 个模块和 14,336 个方法。详见报告的 `method_ownership`。这些数字描述方法归属。一个模块可能同时含多个未支持的结构。

第二份样本全部 541,169 个方法、26,309,363 条指令解码成功。上下文索引有 114,610 个实例，无整体截断。已恢复模块有 1,788,919 个 IR 调用，其中 8,169 处调用的被调方来源追溯达到单次预算上限。使用分析结果时需检查 `truncated`，避免把未追溯到的来源当成不存在。

两包在 `d5a1ef7` 全量回编译，此后逐个比对保留模块的源码哈希，并回编译全部新增模块。当前 106,116 份模块源码均已通过本地 es2abc API 18、O2 编译和重解析。导入、导出、请求顺序及阶段、共享类和并发函数的结构比较均通过。完整和简化视图分别有 5,114 和 1 个模块的共享依赖静态读取次数变化。另对两包全部 98,005 个可独立生成且带懒加载导入的方法重跑双视图回编译，196,010 份源码的依赖绑定及读取目标集合保持一致。次数差异见 `staged_roundtrip` 和 `method_fragments.lazy_roundtrip`。

工作区 671 项测试、每包各 5 项附加检查、12 项报告脚本测试、格式校验、Clippy、ISA 校验、核心库 Wasm 构建和前端回归通过。浏览器按路径打开第二份 HAP，核对 ABC 校验和、8 类资源、模块及方法双视图复制、导入调用跳转和无法完整恢复时的反汇编入口。归档检查覆盖条目大小和 CRC32。签名信息仅解析结构。未安装应用、未执行包内代码，结构回编译无法证明运行时等价。

#### 2026-12-29 Batch 10 共享继承与构造调用

`ae0a75f` 支持从已检查的模块绑定恢复共享父类。导入来源和读指令偏移可从 `base_read_offset` 与原始绑定表关联。显式 `super(value)`、`super(...values)` 和默认构造器的实参转发均计入 `Construct` 调用。转发记录 `forwards_all_arguments`，与空实参列表分开统计。

| 样本 | 归档条目 | 资源 ID / 变体 | 模块 / 总记录 | 剩余 | 可独立生成的 ArkTS 方法 / 总方法 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 原样本 | 5,018 | 17,633 / 203,612 | 23,792 / 24,039（98.97%） | 247 | 233,136 / 431,549 |
| 第二份样本 | 9,439 | 13,609 / 69,866 | 29,262 / 29,874（97.95%） | 612 | 264,445 / 541,169 |

两包的条目大小和 CRC32 全部匹配，配置、签名块、Profile 和证书结构解析成功。第二份样本经前端从 HAP 打开，ABC 校验和一致。抽查一个模块及其中一个懒加载方法，完整和简化源码的复制结果分别与 CLI 相同。未验签，未安装或执行应用。

第二份样本本轮新增 29 个共享派生类模块。两包保留模块的完整和简化源码哈希不变，按阶段核对的 SDK 回编译覆盖 106,108 份源码。本轮还核对了父类来源和构造调用形态。静态读取次数差异见各报告的 `staged_roundtrip` 和 `method_fragments.lazy_roundtrip`。原样本的构造调用分析新增 2,613 处有指令依据的记录。第二份样本完成 1,788,276 处调用的来源分析，其中 8,155 个被调方的追溯触及预算上限。工作区 668 项测试、每包各 5 项附加检查、Clippy、格式校验、前端构建及浏览器回归通过。

#### 2026-12-29 Batch 9 模块入口捕获

`d6a2719` 在完整 ESM 入口验证捕获。Ark 以 `undefined` 作为模块的 `this` 和 `new.target`。只在入口连续写入当前词法环境且无外部跳转或异常入口时恢复这些初值。复用接收者寄存器的后续写入仍随控制流执行。独立方法、箭头函数和 CommonJS 包装函数保留各自的调用约定。

| 样本 | 新增 / 原入口错误 | 成功 / 总记录 | 剩余 | 简化后字节数减少 | 累加器赋值减少 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 原样本 | 27 / 31 | 23,792 / 24,039（98.97%） | 247 | 57.98% | 92.06% |
| 第二份样本 | 36 / 42 | 29,233 / 29,874（97.85%） | 641 | 59.15% | 91.90% |

模块按记录身份比较，已恢复项均保留，两种源码哈希不变。以 `d5a1ef7` 的全量 SDK 回编译为基础，此后每次对新增模块重跑两种视图，覆盖当前 106,050 份源码。完整与简化视图分别有 5,114 和 1 个模块出现共享依赖静态读取次数变化，依赖集合保持一致。结构比较不证明运行时等价。工作区 666 项测试、两份样本各 5 项附加检查、5 项报告比较测试、ISA 校验、模拟接口和嵌入式浏览器回归通过。

#### 2026-12-29 Batch 9 懒加载方法和转导出

单方法的 `decompile` 和 `scan` 命令默认保留 ESM 校验。指定 `--format arkts` 后，方法片段按原始请求顺序输出所引用的依赖。前端按方法实际使用的导入阶段选择格式。带懒加载的片段使用 `.ts` 和 ArkTS 标记，可切换完整、简化视图。方法片段缺少完整模块的初始化和仅有副作用的依赖，不能用于替代模块覆盖率。

| 样本 | ESM 方法 | ArkTS 方法 / 总方法 | 懒加载方法增量 | 模块 / 总记录 | 模块增量 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 原样本 | 182,816 | 233,136 / 431,549 | 50,320 | 23,765 / 24,039（98.86%） | 11 |
| 第二份样本 | 216,760 | 264,445 / 541,169 | 47,685 | 29,197 / 29,874（97.73%） | 16 |

逐方法核对，原先成功项均保留，新增项全部来自 `unsupported_lazy_module_requests`。所有新增方法都通过数据流分析，196,010 份双视图源码都经 es2abc 编译和重新解析。依赖、加载阶段和懒加载读取目标集合保持一致。仅静态读取次数有变化的方法数，在完整和简化视图中分别为原样本 1,688 和 102，第二份样本 1,447 和 135。静态次数不能直接推断运行时读取次数。

```sh
cargo run --release --locked --manifest-path rust/Cargo.toml -p abcde-cli \
  --example lazy_method_roundtrip -- sample.hap /path/to/es2abc
```

`8b9e081` 相对 `2de9e16` 新增的 27 个模块均完成双视图回编译和结构核对。保留模块两种视图的源码哈希均未变化。工作区 663 项测试、每份样本各 5 项附加检查和浏览器回归通过。使用前端打开第二份 HAP，校验 ABC 并抽查同一模块及其懒加载方法，双视图复制内容与 CLI 一致。未执行包内代码。

#### 2026-12-29 Batch 8 共享类方法与静态字段

| 样本 | 方法签名与异步 | 类名自引用 | 静态常量字段 | 成功 / 总记录 | 剩余 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 原样本 | +0 | +6 | +12 | 23,754 / 24,039（98.81%） | 285 |
| 第二份样本 | +14 | +13 | +20 | 29,181 / 29,874（97.68%） | 693 |

`2de9e16` 与 `d5a1ef7` 的全量模块扫描、两种视图和数据流分析按记录身份对比，保留项均无丢失或源码哈希变化。上下文索引无变化。新增 65 个模块的两种源码均完成 SDK 编译、重新解析和结构比对。第二份样本有 4 个完整视图和 1 个简化视图仅共享依赖静态读取次数有变化。首次比较静态值时，原样本有 1 个简化视图的回编译结果无法再次恢复，原因是类名读取使私有数组的归属证明失效。修复后重新验证了全部 130 份新增源码。工作区 659 项测试、每份样本各 5 项附加检查和浏览器双视图回归通过。

共享方法使用首个可选参数的空默认值保留 `Function.length`，实际默认值表达式仍在方法体内执行。剩余参数和异步包装沿用普通方法的验证。类名读取只允许已验证的当前共享类构造器。静态常量要求初始化方法以类为接收者逐个定义同名字段，记录调用和定义偏移，回编译比较时还核对值和顺序。额外调用、外层共享环境、未知字段引用类型和共享继承保留诊断。

#### 2026-12-29 Batch 8 标量运算、迭代器和模块初始化

本轮以 `4619fee` 为基线，统计到 `d5a1ef7`。完整源码与简化源码均以 SDK 的 es2abc 重新编译并解析。共检查 105,740 份源码，导入、导出、请求顺序、加载方式、共享类和并发函数的结构比较均通过。两份包的保留模块在两种视图下的源码哈希均未变化。

| 样本 | 上轮成功 | 本轮成功 / 总记录 | 新增 | 剩余 | 上下文 | 已追踪调用 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 原样本 | 23,686 | 23,736 / 24,039（98.74%） | 50 | 303 | 73,750 | 1,433,501 |
| 第二份样本 | 28,893 | 29,134 / 29,874（97.52%） | 241 | 740 | 114,610 | 1,771,693 |

第二份样本新增模块中，42 个来自严格删除与数值转换，72 个来自迭代器条件与无条件退出，41 个来自共享实例字段，86 个来自本地模块写入前的初始化检查。异常分支继续使用检查前的状态。所有成功模块都完成两种视图、定义与使用关系、调用来源分析。两个上下文索引无截断。

完整视图中，原样本 3,479 个模块和第二份样本 1,630 个模块出现共享依赖静态读取次数变化。每个方法读取的依赖集合保持一致，简化视图这项变化均为零。回编译只比较可观测的结构事实，未执行包内代码。工作区 653 项测试、每份样本各 5 项外部检查和浏览器双视图回归通过。

#### 2026-12-29 Batch 7 模块加载与双包回归

两份 ABC 13 样本使用 \`scan-modules --format arkts\`，分母包括 JSON、注解和其他无可执行入口的记录。基线为 Batch 4 前的 \`2d3a612\`。模块恢复数要求源码通过对应格式校验，另行统计方法片段和上下文。

| 样本 | Batch 4 前 | 共享依赖完成后 | 加入 BigInt | 加入 CommonJS | 相比基线增加 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 原样本 | 23,240 | 23,590 | 23,608 | 23,686 / 24,039（98.53%） | 446 |
| 第二份样本 | 27,943 | 28,512 | 28,788 | 28,893 / 29,874（96.72%） | 950 |

原样本相对前一份报告新增 146 个模块。两份样本的已恢复模块均完成双视图、数据流与调用来源分析。保留的原模块两种源码哈希不变。第二份样本中的大初始化器触发过上下文截断，分模块回收失效捕获信息后，索引包含 113,486 个上下文，未丢失原有路径。宽分派节点推迟至普通节点传播完成后处理，可在原工作量上限内完成大型状态机的定义与使用关联。

第二份样本按阶段回编译全部成功模块的两种视图，保留项通过源码哈希对齐。首次重解析有 11 份结果因重复复制依赖路径超出预算，改为按请求索引共享路径后，重新验证全部 6 个相关模块的两种视图，均通过。共 57,786 份源码通过编译、重新解析及模块结构比对。有 1,629 个完整视图仅共享依赖的静态读取次数变化，简化视图中该项为零。未执行包内代码，回编译不验证运行时等价性。工作区 644 项测试、5 项外部样本检查和浏览器双视图回归通过。

#### 2026-12-29 Batch 6 并发函数与依赖集合

完整恢复从 **23,493 增至 23,540 / 24,039（97.92%）**，剩余 499 个。上次首个错误为 `unsupported_closure_kind` 的 58 个模块包含 54 个并发函数相关失败和 4 个生成器相关失败。本次完整恢复 47 个，另有 7 个继续遇到迭代器、共享字段、异常、BigInt 或并发请求校验问题。详见并发函数回归报告。

原有模块两种源码的哈希均未变化。上下文从 71,936 增至 72,073，无丢失。新增模块含 55 个并发函数，两种视图共 94 份源码通过 es2abc API 18、O2 回编译及重解析。逐模块比较的并发函数类型与请求集合、导入、导出和请求阶段均一致。公开样例验证了普通调用、异步兑现、拒绝及嵌套回调的行为，未执行 Ark 并发调度。

#### 2026-12-29 Batch 6 异步、捕获与异常控制流

同一样本的 24,039 个 record 中，成功模块从 **23,415 增至 23,493（97.73%）**，新增 78 个，剩余 546 个。按上一轮的首个错误分类，39 个异常区域失败中有 37 个完整恢复，33 个异步协议失败中有 30 个完整恢复。其余 5 个模块继续遇到迭代器或异步协议诊断。另有 11 个来自隐式参数、内部标记与迭代器的处理。详见分阶段回归报告。

保留的 23,415 个模块在完整和简化两种视图中逐份哈希相同。全部成功模块完成 IR 索引、数据流分析和调用来源查询。上下文从 71,916 增至 71,936，无丢失，另有 9 个既有上下文补全模块状态证明。新增的 156 份源码通过 es2abc API 18、O2 回编译与重解析，依赖请求、导入和导出一致。原始产物只用于静态验证，运行时对照使用公开样例。

#### 2026-12-29 Batch 5 派生构造器和方法归属

在 24,039 个 record 中，成功模块从 **23,321 增至 23,415（97.40%）**，新增 94 个，剩余 624 个。原先首个错误为 `unsupported_super_protocol` 的 51 个模块中，50 个完整恢复，1 个仍需处理迭代器异常分发。40 个 `unsupported_super_context` 模块全部恢复。另外 4 个来自构造器分支合流和隐式寄存器读取。详见回归报告。

保留模块的两种源码哈希及 71,916 个上下文保持一致。所有成功模块均完成 IR 索引、数据流分析和调用来源查询。新增 94 个模块的完整和简化源码共 188 份通过 es2abc API 18、O2 回编译与重解析，模块请求、导入和导出一致。原始产物只用于静态验证。公开样例验证了分支未初始化、替代返回对象、提前调用回调、原型更新、静态方法、异步方法和读写接收者等情况。

#### 2026-12-29 Batch 4 迭代器协议

同一份 ABC 13 样本的 24,039 个 record 中，成功模块从 **23,240 增至 23,321（97.01%）**，剩余 718 个。原先首个错误为 `getiterator` 的 122 个模块中，81 个完整恢复，9 个在后续阶段遇到其他错误，32 个仍需验证迭代器协议。详见分阶段回归报告。

| 验证阶段 | 新增模块 | 累计成功 |
| --- | ---: | ---: |
| 区分迭代结果与元素，恢复固定长度解构 | 20 | 23,260 |
| 终止路径上的寄存器复用和异常区域内退出 | 25 | 23,285 |
| 分支更新和捕获后的状态恢复 | 14 | 23,299 |
| 首项即退出的循环和嵌套返回 | 15 | 23,314 |
| 不同的退出后继和分离的结果赋值 | 7 | 23,321 |

每个阶段均按 record 身份比较，原有成功模块未丢失，AST 验证失败为零。与 Batch 3 相比，保留模块的完整和简化源码哈希均未变化。全部 23,321 个成功模块完成两种视图生成、IR 索引、数据流分析和调用来源查询。71,916 个上下文全部保留，其中 2 个新增模块初始化证明。

新增 81 个模块的两种视图共 162 份源码，经 es2abc API 18、O2 回编译及重解析，模块请求、导入和导出一致。运行时行为只用公开 O0 和 O2 样例验证，覆盖关闭失败时的异常优先级、重复迭代、参数和接收者、异步拒绝、嵌套退出和解构的部分写入。

#### 2026-12-29 对象字面量和数组写入

在同一份 ABC 13 样本的 24,039 个 record 中，成功模块从 **23,104 增至 23,240（96.68%）**，剩余 799 个。逐阶段按 record 身份比对，原有成功模块全部保留，完整和简化源码的哈希均未变化。详见回归报告。

| 阶段 | 新增成功模块 | 累计成功模块 |
|---|---:|---:|
| Batch 2 对象方法 | 63 | 23,167 |
| Batch 2 访问器 | 23 | 23,190 |
| Batch 3 数组接收者和展开后的写入 | 50 | 23,240 |

按基线首个失败原因分组，108 个对象字面量相关模块中有 87 个恢复成功，21 个遇到其他限制。59 个属性接收者未证明的模块中有 49 个恢复成功，另有 1 个此前被字面量问题挡住的模块现在也报告这一原因。当前首个失败为 `getiterator` 的模块有 122 个，其中 4 个来自原字面量组。

所有 23,240 个成功模块均完成 IR 索引、数据流分析和调用来源查询。对新增 136 个模块的两种视图分别执行 es2abc API 18、O2 回编译和重解析。272 份源码全部通过，模块请求、导入和导出一致。运行时行为测试使用公开 O0、O2 样例，未执行真实产物的恢复源码。

上下文索引中，373 条对象方法创建关系通过结构验证，其中 38 条获得可用的创建上下文。同一基本块内，若 `sta` 紧邻累加器的未初始化检查，正常路径可证明寄存器副本也已初始化。异常边和可跳入检查指令的路径不使用此证明。上下文从 55,757 增至 71,916，旧 ID 全部保留。1,517 条旧记录获得模块状态证明，另有 6 个模块入口因新发现的子路径存在未证明的共享写入风险而撤销该证明。

#### 2026-12-28 模块恢复基线

2026-12-28 在同一份 ABC 13 输入上，完整恢复的模块从 **21,179 增至 23,104**，占全部 24,039 个 record 的 **96.11%**。本轮净增 1,925 个模块，覆盖率提高 8.01 个百分点。38 次阶段扫描均按 record 身份确认此前成功的模块仍然成功。详见本轮汇总报告。

按基线的首个失败原因固定三组记录，其中 869 个已能完整恢复。表中最后一列包含先前被其他错误挡住、本轮才首次报告该原因的记录。

| 基线首个失败原因 | 基线数量 | 本轮恢复 | 原因未变 | 遇到其他限制 | 本轮全部同类失败 |
|---|---:|---:|---:|---:|---:|
| 异常区域 `unsupported_exception_region` | 373 | 318 | 25 | 30 | 37 |
| 迭代器 `unsupported_instruction: getiterator` | 335 | 273 | 53 | 9 | 118 |
| 捕获初始化 `unsupported_capture_initialization` | 313 | 278 | 0 | 35 | 0 |

还有 935 个 record 无法完整恢复。按当前首个错误计数，前三类是未支持的模块类型 123 个、未验证的 `getiterator` 变体 118 个和共享模块 93 个。未恢复的记录继续保留诊断。单个输入上的覆盖率不能代表其他 ABC 版本或应用。

此前成功的 21,179 份完整源码逐模块哈希一致。简化视图仅有一份旧输出变化，核对两版源码确认移除了原样重抛异常的四行包装。以下统计按本轮全部 23,104 个模块比较两种视图。

| 指标 | 完整源码 | 简化源码 | 降幅 |
|---|---:|---:|---:|
| UTF-8 字节数 | 682,292,610 | 285,734,727 | 58.12% |
| 行数 | 22,864,212 | 10,145,280 | 55.63% |
| 累加器赋值标记 | 8,305,315 | 644,046 | 92.25% |
| `Reflect.apply` 标记 | 825,005 | 121,562 | 85.27% |

全部 23,104 个模块完成了原始 IR 索引、数据流与调用来源查询。194,335 个调用表达式可以追溯到候选导入绑定，均关联了原始调用指令，按模块内所属方法和 PC 去重共 185,226 个位置。另有 4,567 个被调表达式的回溯遇到循环，4,466 个触及追踪预算，调用方可读取 `cycle` 和 `truncated`。这些是函数内静态候选，不能直接推断运行时目标。结构索引解码了 431,549 个方法，保留原有 55,387 个上下文 ID，新增 370 个。

两种视图共 46,208 份 ArkTS 均通过本地 es2abc 的 API 18、O2 回编译和重新解析。请求顺序与阶段、导入导出、9,493 个 Sendable 类的结构及共享读取来源一致。完整视图有 3,478 个模块的共享导入静态读取次数变化，简化视图为 0。静态次数不代表运行次数。

行为测试仅在 Node 中执行仓库的公开样例。未执行私有应用，也没有进行 Ark VM 运行时差分。[finally 样例](core/tests/fixtures/finally/README.md)的 `returned` 有一处特例。编译器将返回前的 `finish()` 放在保护区内，若该调用抛错，异常表会让处理器再执行一次 `finish()`。两种输出都保留这条路径，测试以序列化异常表为准。

### 历史基线

第一轮在 24,039 个 record 中将完整模块恢复数从 15,741 增至 16,097，详见第一轮回归报告。上一轮数据流验证中，同一输入有 **21,179 个**模块能恢复并生成两种视图，占 **88.10%**。之前的 16,097 个成功模块全部保留，完整源码逐模块 SHA-256 相同。简化效果按这批固定模块比较。

| 指标 | 初始简化视图 | 上一轮简化视图 | 降幅 |
|---|---:|---:|---:|
| UTF-8 字节数 | 202,650,141 | 143,965,026 | 28.96% |
| 行数 | 7,386,495 | 4,957,643 | 32.88% |
| 累加器赋值标记 | 881,800 | 361,155 | 59.04% |
| `Reflect.apply` 标记 | 189,490 | 44,163 | 76.69% |

两种输出共 42,358 份均通过 es2abc 回编译和重新解析。请求阶段、导入导出和 8,473 个 Sendable 类的结构一致。完整视图的 3,456 个模块存在共享导入静态读取次数差异，简化视图为 0。指令出现次数与运行时实际执行次数需分开解释。行为对照覆盖公开样例和 Node 中的受控场景，未执行原应用或 Ark VM 差分。

同一份 ABC 中，完整模块 IR 有 142,426 个调用表达式能沿数据流追溯到导入绑定。均可关联原始调用指令，按所属方法及 PC 去重得到 135,058 个位置。结构索引解码全部 431,549 个方法，记录 9,619 个 Sendable 类。结构解析、创建路径、完整源码和候选调用各自独立统计。剩余 2,860 个 record 按首个失败原因计数，前三类为异常区域（373）、迭代器变体（335）和捕获初始化（313）。完整数据和验证边界见上一轮回归报告。
