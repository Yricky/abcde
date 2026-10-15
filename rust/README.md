# Rust ABC → Oxc 反编译链路

独立 Rust library + CLI，当前版本 0.4.0。直接读取 ABC 或 HAP 中的 ABC，将支持的方法体和 ESM 初始化恢复为 JavaScript；现有 Kotlin 工程无需改动，也不需要 Gradle。

```text
HAP / ABC
  → 边界检查、版本检查、类/方法/Code/异常表、MSL 索引和 MUTF-8
  → ISA 指令解码（保留偏移、操作数类型）
  → CFG、分支目标验证
  → 常量池、真实模块绑定、词法环境数据流、definefunc 递归恢复与无用隐藏参数副本消除
  → 自有 typed source IR（语句携带 ABC offset）
  → Oxc AstBuilder 直接构造函数、闭包、属性定义和 import/export AST
  → Oxc Codegen
  → Oxc Parser + SemanticBuilder 检查生成结果
```

Oxc 接入发生在 AST 构造处，没有先拼接 JS 再 parse 充当 AST 集成。生成后的 parse 仅用于验证。Oxc 不负责理解 Ark 指令、恢复闭包和异常控制流。

## 使用

需要 Rust 和 Node。当前使用 Rust 1.95.0、Node 20.20.2 验证；Cargo 声明最低 Rust 1.94。Oxc 固定为 0.137.0，依赖版本由 `Cargo.lock` 锁定。

在仓库根目录执行：

```sh
cargo build --release --locked --manifest-path rust/Cargo.toml

# 列出方法偏移、名称、所属 record、寄存器数和代码长度
rust/target/release/abcde inspect sample.hap --filter get --limit 20

# 同一 HAP 中有多个 ABC 时，单方法操作必须选择 --entry
rust/target/release/abcde disasm sample.hap --entry ets/modules.abc \
  --method 0x39b7e9 --out instructions.json

# 生成单方法 JS，以及包含 CFG、typed IR 和字节码来源偏移的 sidecar
rust/target/release/abcde decompile sample.hap --entry ets/modules.abc \
  --method 0x39b7e9 --out method.js --ir method.ir.json

# 含恢复出的 import 时使用模块文件；需原始依赖或提供对应 loader
rust/target/release/abcde decompile sample.hap --entry ets/modules.abc \
  --method 0x39bb79 --out method.mjs --ir method-with-imports.ir.json

# 按完整 record 名恢复模块初始化、共享绑定与导出
rust/target/release/abcde module sample.hap --entry ets/modules.abc \
  --record 'exact-record-name' --out module.mjs --ir module.ir.json

# 按 record 扫描模块恢复；默认保存前 20 个成功模块
rust/target/release/abcde scan-modules sample.hap --out /tmp/abc-module-report

# 全量扫描全部 ABC、全部方法；默认只保存每个 ABC 的前 20 个成功样本
rust/target/release/abcde scan sample.hap --out /tmp/abc-report

# 可选：保存每个成功方法的 JS/IR；真实大包会产生很多文件
rust/target/release/abcde scan sample.hap --out /tmp/abc-report-all --emit-all
```

方法 offset 是 ABC 文件中的方法记录地址；指令 offset 是相对该方法 Code 的偏移。方法选择默认十进制，`0x` 前缀表示十六进制。`--out`/`--ir` 不覆盖已有文件，扫描要求新目录。

当前机器默认的 macOS 27 SDK 与已选 linker 不匹配。若本机链接报 SDK 架构错误，可在以上 Cargo 命令前设置已安装的 SDK：

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk
```

库接口为 `abcde::decompile(&abc, &method, &isa)`，返回 `source`、typed IR、CFG、状态机标记、诊断和被消除的指令偏移。新增 imports、导入槽位及原始名称、局部词法槽位及调试名称提示、词法环境/常量缓冲区计数。`decompile_decoded` 可复用已解码指令；批量调用优先使用 `decompile_decoded_with_isa` 复用 ISA。`closures` 记录父/子方法、创建指令、FunctionKind、name/length 和捕获环境身份；词法槽位携带 owner_method，区分不同函数的同偏移分配。CFG、`state_machine`、隐藏参数/词法指令的消除偏移仅描述根方法；closures、带 owner 的绑定来源和特性计数包含已展开的子函数。`emit_with_imports` 直接构造包含 import 的 Oxc Program。

## 当前支持范围

- ABC 版本明确允许 `12.0.6.0`（人工二进制 fixture）和 `13.0.1.0`（真实 HAP 验证）。指令 schema 来自仓库 `modules/abcde/.../isa.json`，其版本标签为 `24.0.0.0`；这不代表已验证所有历史版本。
- 原始值、字符串、寄存器与参数、算术/比较/位运算、ToBoolean、自增自减、空对象/数组、属性读写、普通调用、显式 receiver 调用、构造调用、return/throw。
- `jmp`、`jeqz`、`jnez`：按 Ark interpreter 的布尔值/数值判断语义处理，不替换成宽松相等判断。自增自减保留 BigInt/ToNumeric 行为。
- 无环 CFG 尝试恢复 `if/else`；有回边或未能结构化的 CFG 输出可执行 `while/switch` 状态机，报告中单独计数。
- 仅消除无副作用且目标局部寄存器在整个方法中从未被读取的隐藏参数复制。范围调用的隐式寄存器读取也纳入检查；活跃的 FunctionObject/NewTarget 仍然报错。
- 保留 getter、调用等操作的求值顺序。显式 receiver 调用使用标准 `Reflect.apply`，相应结果带有“该 intrinsic 不得被应用替换”的诊断。
- 保留类字段、FunctionKind 原始信息和 debug 指针；惰性解析 ModuleRecord、普通字面量数组、作用域名称缓冲区。模块模式使用 local/indirect/star exports 生成真实导出声明。
- `createobjectwithbuffer` / `createarraywithbuffer` 支持字符串、整数、double、布尔值和 null。每次执行创建新对象/数组，保留属性顺序和计算属性 `__proto__` 的数据属性含义。方法、访问器、类型化缓冲区仍拒绝；对象 INTEGER 高位为 1 时，已核对的运行时分支存在 signed/unsigned 差异，暂时拒绝，数组按已核对的 uint32 语义处理。
- `ldexternalmodulevar` 及 wide 形式按真实 **regular import 槽位**恢复 named/default import 活绑定，保留原始 OHM URL，不猜 npm 路径。只有后续在可观察操作前检查 Hole 的模式才接受，允许跨过无副作用的寄存器复制。缺少检查或把检查延后到调用、分支、属性写入之后的情况会拒绝，避免提前抛出 TDZ 错误。
- `getmodulenamespace` 按 **module request 索引**恢复 namespace import。仅接受能在同一 ABC 中验证为 ESM 的目标；native、CommonJS、JSON、跨 HAP 或未解析的目标不会被错误转换成通用 ES namespace。
- `newlexenv`、`newlexenvwithname`、`ldlexvar`、`stlexvar`、`poplexenv` 与 Hole 检查经过 CFG 数据流分析。记录分配点、深度、槽位、初始化状态及内部环境值；合流要求环境栈一致，不能证明值可用时拒绝。可表示的局部槽位输出 `let`，原始名称保留为 sidecar 提示，不凭名称猜捕获关系。`newlexenv` 写入累加器的内部对象不能泄漏到普通 JS 运算。

- `definefunc` 用真实 MSL MethodId 查找子方法并递归降低，直接构造匿名普通函数/箭头函数 AST。FunctionKind 按 bits 8–15 解码（已修复此前误读索引区编号的问题）。目前仅接受 FUNCTION=1、NC_FUNCTION=2；不把 async/generator/sendable 当作普通函数。
- 捕获采用“所属方法 + 环境分配点 + 槽位”的共享 `let` 绑定，保留父子/兄弟函数之间的后续写入及不同父函数调用的独立性。仅接受创建时已初始化的外层槽位；拒绝捕获环境中的 Hole/internal 写入和 CFG 环上的重复分配。`poplexenv` 后返回的函数仍可引用已捕获绑定。
- 箭头函数通过已恢复的词法槽位获取捕获值；活跃的隐式 this/new.target/FunctionObject、arguments 用法仍拒绝。已证明无用的隐藏参数复制会删除。普通嵌套函数保留动态 this、arguments 和可构造性。
- 嵌套函数的 `.name` 按 MethodLiteral 规则解码，`.length` 使用 definefunc 的显式操作数；用 `Object.defineProperties` 和无原型描述符设置元信息，输出诊断说明依赖未被替换的标准 intrinsic。显式 ESCallType annotation 暂时拒绝，缺失时采用运行时默认的三个隐藏参数。
- 子函数 imports 合并到同 record 的模块片段中，保持活绑定；跨 record 定义暂不接受。递归展开限制为 16 层、128 个方法实例、10 万条嵌套指令；循环方法引用报错，不生成占位函数。

`decompile` / `scan` 的成功输出仍是**方法体恢复结果**。没有 import 的结果标为 `strict_callable_method_body`，带 import 的结果标为 `es_module_method_fragment`。后者不是完整模块：没有恢复初始化顺序、side-effect-only imports 或导出变量状态。顶层方法仍是调用投影，需调用者提供原始调用环境；嵌套 definefunc 已保留受支持的函数种类和经证明的捕获。尚未恢复类与构造器约束、独立扫描时缺失的外层环境、延迟初始化/循环捕获、async/generator 状态机和 TypeScript 类型。调用者需提供原有 this、实参、全局环境及依赖链接方式。函数和局部参数采用合成名称，部分结果仍带有较多寄存器临时变量。

`module` / `scan-modules` 新增独立的 `recovered_es_module` 输出：选择 record 的唯一 `func_main_0`，按首次 `stmodulevar` 的实际位置生成 `let`，后续写入及嵌套函数共享同一绑定。保留 local export 别名、named/default/namespace imports、未读取的静态导入、indirect/star exports 和原始请求顺序。模块 API 为 `abcde::module::decompile(&abc, record_name, &isa)`，sidecar 包含模块元数据及带 owner 的槽位来源。

当前模块恢复仅接受普通 ESM、直线初始化器和已支持的闭包树。每个 local export 槽必须有无条件初始化；子函数写入要求其创建前该槽已初始化，可能未初始化的读取必须有可证明的 Hole 检查。依赖必须能在同一 ABC 验证为普通 ESM；shared、lazy、top-level await、native/CommonJS/JSON 和未知目标明确拒绝。输出保留原始请求，需要调用者提供对应模块及 loader；尚未自动导出整包依赖图。

属性定义覆盖 `definepropertybyname`、`definefieldbyname`、`callruntime.definefieldbyvalue/index`，恢复 writable/enumerable/configurable 均为 true 的 own data property，保留 ACC 和异常行为。`stownbyname/value/index` 及已存在的 wide 形式仅在同一基本块可证明 receiver 是未逃逸的新对象时接受，数组仅接受 index stores；未知 receiver、类/prototype 和 nameset 变体仍拒绝。使用标准 `Object.defineProperty` / `Object.setPrototypeOf`，描述符无原型，避免继承的 get/set 干扰；与原有 Reflect.apply/defineProperties 一样，要求 intrinsic 未被应用替换。

尚未验证的 opcode、异常区域和活跃隐藏参数会产生明确错误，包含方法、指令名和偏移，不输出伪运行时辅助函数或空实现。暂不做 minify：压缩不能代替语义恢复。

字符串目前拒绝未配对 UTF-16 surrogate，不会静默替换；支持 NUL 和配对 surrogate。尚未校验 ABC Adler-32 checksum。输入有大小/计数限制：单 ABC 512 MiB、方法总数 100 万、单方法解码 100 万条指令、CFG 4,096 块、寄存器帧 65,536 槽，以及按输入大小 4 倍计费的解析分配预算。超过限制会显式报错；这些是工程限制，不是 ABC 格式上限。

## 扫描报告与真实包结果

`summary.json`（schema 2）包含文件 SHA-256、ABC 版本、各阶段计数、流水线首先报告的失败原因分布、opcode 频次和样本路径。新增带 import、词法环境、常量缓冲区及闭包的成功方法计数，这些分类允许重叠。`recovered_nested_functions` 是成功输出中展开的子函数实例数，可能重复，不计入方法覆盖率分子。`abc-N/methods.jsonl` 逐条记录所有扫描方法的结果。损坏或不支持版本的 ABC 单独报告，仍继续处理 HAP 中其他条目。

`complete` 表示是否完成全部条目的全量扫描，**不表示全部方法反编译成功**。`scan` 正常写出含失败项的报告时退出码为 0；读取容器或写入报告失败时非 0。`decompile` 对不支持的方法直接非 0。`--limit N` 会限制每个 ABC 的方法数，并如实标记扫描不完整。模块扫描使用独立的 `abc-N/modules.jsonl` 和 record 计数；其 `--limit N` 限制每个 ABC 的 record 数，含不满足普通 ESM 条件的 record。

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
cargo test --locked --manifest-path rust/Cargo.toml
cargo clippy --locked --manifest-path rust/Cargo.toml --all-targets -- -D warnings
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

下一步优先推进：

1. 在模块上下文内恢复类、构造器与 prototype，结合 `defineclasswithbuffer`、`definemethod`、super 和 getter/setter 的真实运行时语义；扩展属性 receiver 证明，避免直接放宽 own store。
2. 模块初始化 CFG、延迟捕获与更完整的环境归属。对 shared/native/lazy 等依赖建立明确协议后再开放，保留 TDZ 与初始化顺序约束。
3. 异常边和 completion record，恢复 try/catch/finally；随后推进 SSA、自然循环、表达式合并及 async/ArkUI 模板。Oxc 继续负责最终 AST 与代码生成。
