# agent-core

平台无关、可嵌入的 Rust Agent 核心。接收目标、约束和可用工具，协调模型决策与脚本执行，通过验证与恢复推进任务，输出可追踪的结果。

当前阶段：最小同步工具循环。架构图描述后续目标，不表示模块已经全部实现。

后续工作见[待实现清单](TODO.md)，包含模型协议、网络接入、流式响应、多工具调用及上下文等能力。

## 代码边界

```text
crates/core            核心接口、消息、循环、上下文管理
crates/openai-adapter  共享模型协议转换 → core
crates/model-http     共享 Rust HTTP / SSE 模型接入 → core + adapter
hosts/desktop          桌面配置、工具与演示 → core + model-http
hosts/harmony          鸿蒙 UI、原生桥接与配置 → core + model-http
hosts/server           云端会话、工具与 HTTPS 服务 → core + model-http
```

鸿蒙宿主通过原生异步工作线程调用 Rust core，并复用协议适配层接入云端模型；
构建与运行说明见 [HarmonyOS host](hosts/harmony/README.md)。

也可由云端宿主运行 core，手机作为 HTTPS 客户端发送任务、读取会话；
模型密钥保留在服务器。部署说明见 [Server host](hosts/server/README.md)。

### 依赖关系

先看核心职责：控制循环协调上下文、模型与工具，消息记录贯穿整个循环。图中实心箭头表示代码依赖，由使用方指向被依赖方；虚线空心三角表示实现接口。

实线框表示职责模块，黄色虚线框表示能力边界：`Model` 是 trait，由宿主实现；`Tool` 是含执行函数的结构体，由宿主配置。具体模型与工具实现在 core 外。压缩等预留细节不在主图展开。

共享 Agent 定义位于宿主与 core 之外；当前 `agents/*/agent.json` 包含名称和指令，由鸿蒙宿主打包加载。桌面端加载、工具声明和参考资料尚未实现。每个 agent 保留独立会话，切换和应用重启时恢复；core 不依赖 Agent 定义或其文件格式。

![Agent 核心职责与协作](docs/architecture/core-layers.svg)

![Agent run sequence](docs/architecture/run-sequence.svg)

The sequence includes saves for tool-batch intent, each tool result and accepted
compaction updates. Save failures stop execution; unresolved calls after a crash
require reconciliation and are never replayed automatically.

流式文本已实现：协议适配层解析增量，core 通过回调交给宿主，完成后记录完整回复。现已支持每次回复多个流式工具调用，完成并校验后由 core 执行。

下面单独展示代码依赖方向：

```mermaid
flowchart BT
    Core["核心 · agent-core<br/>Model 接口、消息类型、执行循环、上下文"]
    Adapter["模型协议适配层 · agent-openai-adapter<br/>core 数据与模型服务 JSON 协议互转"]
    Transport["模型接入 · agent-model-http<br/>HTTP、SSE，实现 Model"]
    Host["宿主 · desktop / harmony<br/>配置、工具、组装启动、展示"]

    Adapter -->|使用核心数据类型| Core
    Transport -->|实现 Model| Core
    Transport -->|调用协议转换函数| Adapter
    Host -->|调用 run / run_stream| Core
    Host -->|创建并注入 HttpModel| Transport
```

箭头表示代码依赖：使用方指向被依赖方。core 不依赖模型协议适配层或宿主。

- **core** 定义 `Model` 接口与通用数据类型，负责 agent 执行流程。
- **模型协议适配层** 辅助宿主实现 core 接口，只负责协议数据转换，不负责 HTTP，也不直接实现 `Model`。
- **共享模型接入** `agent-model-http` 实现 `Model`，组合 HTTP、SSE 解码与协议转换。
- **宿主** 依赖 core 和共享模型接入，创建 `HttpModel` 并注入 core；配置、UI 和平台桥接仍由宿主负责。

运行时：宿主调用 `run()` → core 调用 `Model::reply()` → 共享 `HttpModel` 使用协议适配层构造请求、发送 HTTP、解析响应 → core 根据回复继续执行。代码依赖方向与运行时调用方向不同。

当前桌面与鸿蒙宿主复用同一个 Rust HTTP / SSE 接入；未来 ESP32 宿主可以复用 core 与协议适配层，按运行环境选择传输实现。

core 内部由 `lib.rs` 统一导出，`session.rs` 定义会话状态，`message.rs` 定义消息，`model.rs` 定义模型接口与回复，`tool.rs` 定义工具，`runner.rs` 实现循环；`context/mod.rs` 管理上下文预算。

根目录通过 Cargo workspace 管理三个 crate。core 不依赖适配层或宿主，也不感知鸿蒙、ESP32。各平台宿主可以复用协议转换，并提供自己的网络和工具实现。

## 第一课：最小工具循环

阅读顺序：[统一入口](crates/core/src/lib.rs) → [执行循环](crates/core/src/runner.rs) → [电脑演示](hosts/desktop/src/bin/basic.rs)。core 无第三方依赖；独立的 OpenAI 适配 crate 使用 `serde_json`。

```sh
cargo run -p agent-desktop --bin basic
cargo test --workspace
```

`run()` 借用宿主持有的 `&mut Session`，循环调用 `Model::reply()`。模型返回 `ToolCalls(Vec<ToolCall>)` 时，核心按顺序执行这一批工具，把每个成功或失败结果追加到对话，再请求模型；模型返回最终回答时结束，返回 `Ok(())`。达到轮数上限则报错，已经追加的消息仍保留。上限按每次 `run()` 单独计算。

连续会话由宿主复用同一个 `Session`，其中 `messages` 保存历史，`usage` 保存用量基准。每次调用前追加用户消息：

```rust
let budget = agent_core::context::ContextBudget { max_chars: 10000 };
let mut session = agent_core::Session::new(vec![
    Message::System("根据用户信息和工具结果回答，不要猜测。".into()),
    Message::User("我的预算是100元".into()),
]);
run(&mut session, &mut model, &tools, 4, &budget)?;

session.messages.push(Message::User("刚才预算是多少？".into()));
run(&mut session, &mut model, &tools, 4, &budget)?;
```

上下文预算规则独立放在 `crates/core/src/context/mod.rs`。每次请求模型前统计消息正文、工具调用 ID、名称、参数及成功/失败结果的 Unicode 字符数，允许等于上限，超限返回错误且不删除消息。不计工具定义、角色标签及 JSON 包装，也不是 token 估算，不能直接对应服务商的上下文窗口。当前不限制结果生成时的内存，也不自动裁剪或摘要；工具返回超长内容后，会在下一次模型调用前停止。

系统指令由宿主提供，协议层转为 `role: "system"`，core 不内置业务提示词，也不保证模型一定遵循指令。

宿主需要新会话时创建新的 `Session`。core 不保存全局会话，也不在调用间清空消息；`SessionManager` 可注入存储保存运行边界及工具/压缩检查点；鸿蒙宿主提供私有 JSON 文件存储与恢复，支持摘要压缩。

演示使用预设模型响应与虚拟页面，不调用真实模型或手机。目的是先看清消息流；后续由宿主替换模型与工具实现，接入真实场景。

本版使用 Rust 标准库、同步调用和文本参数，支持宿主提供 `Message::System`，没有提示词模板管理或自定义 JSON Schema；鸿蒙宿主提供 JSON 文件持久化。支持协作式取消流式请求；循环上限本身不能中断正在执行的模型或工具调用。出错时可从宿主持有的消息列表检查中间轨迹，但这不等于支持安全恢复任务。已验证鸿蒙宿主构建与真机运行；ESP32 构建尚未验证。

## 第二课：最小模型协议转换

阅读 [OpenAI 适配器](crates/openai-adapter/src/lib.rs)。文本入口与工具入口：

- `build_request()`：将用户和助手消息转换为 OpenAI 兼容 Chat Completions 请求 JSON。
- `parse_response()`：将正常文本或工具调用批次转换为 `ModelReply`。

```sh
cargo test -p agent-openai-adapter
```

协议转换放在独立的 `agent-openai-adapter` crate，依赖 `agent-core`，不引入 HTTP 客户端。`build_request_with_tools()` 支持序列化一批工具调用及其配对结果；非流式响应可解析一批调用：序列化工具定义和历史，模型返回的调用 ID 原样保存，工具结果用同一个 `tool_call_id` 回传。参数暂固定为 `{"input":"文本"}`，协议层与核心文本参数互转。空调用批次、重复 ID、无效参数、缺少 ID、截断响应和不配对的结果明确报错。

协议参考：[Chat Completions API](https://developers.openai.com/api/reference/resources/chat)。这里只实现明确声明的子集，不承诺完整兼容。

## 第三课：接入真实模型

阅读 [桌面入口](hosts/desktop/src/bin/real_model.rs) → [共享模型接入](crates/model-http/src/lib.rs) → [具体工具](hosts/desktop/src/tools/mod.rs)。入口负责配置、组装与启动；`HttpModel` 实现 `Model::reply()`，调用共享协议转换，再由 `reqwest` 发送 HTTP。核心没有增加网络依赖；HTTP 客户端位于共享 `agent-model-http` crate。

PowerShell 中先设置 `MODEL_API_URL`（完整 Chat Completions 地址）、`MODEL_NAME`、`MODEL_API_KEY` 三个环境变量，再运行：

```powershell
cargo run -p agent-desktop --bin real_model
```

密钥不要写入源码或提交。默认任务让真实模型调用模拟 `read_page`，工具返回页面标题和校验码，再由模型回答，最多调用模型四轮。请求超时为 120 秒，HTTP 失败返回状态码，不自动重试。协议转换在 `crates/openai-adapter`，HTTP / SSE 网络接入在 `crates/model-http`，工具实现在 `src/tools/mod.rs`，由 `src/lib.rs` 导出。已通过 `vol / zhipu/glm-5.4` 实测闭环，尚未读取真实手机页面。

## 架构视图

### 用例视图

调用方是宿主应用，由其转交用户目标与授权输入。核心提供任务执行、暂停恢复和结果追踪能力。

![用例视图](docs/architecture/01-use-cases.svg)

业务目标、技能与工具由调用方定义；核心不内置应用名称、设备类型或具体业务流程。

### 逻辑视图

六个核心元素：目标与状态、上下文、模型、工具、控制循环、验证与反馈。控制循环协调“上下文 → 模型 → 工具 → 验证”的闭环，目标与状态为决策提供依据，并接收反馈更新。

![逻辑视图](docs/architecture/02-logical.svg)

图中的模型表示核心对模型能力的使用，具体接入由宿主实现；工具的具体实现、业务验证规则同样由宿主提供。技能、脚本与持久化是支撑扩展，未在这张核心图中展开。候选最终回答仍需经过完成验证，不能仅凭模型自述判定成功。

### 运行视图

核心作为库编译进宿主，不额外部署 Agent 服务。宿主提供调度、模型传输、工具执行和存储。核心按请求与结果推进任务，不假设进程、线程、事件循环或 RTOS 的具体实现。

![进程与运行视图](docs/architecture/process.svg)

通用任务的交互时序单独呈现，展示上下文、模型、工具与验证之间的反馈。

![任务交互时序](docs/architecture/03-runtime.svg)

### 开发视图

核心仓维护公共 Rust API、核心实现、契约测试、参考宿主与文档。各宿主工程实现适配，通过固定版本引入核心。

![开发视图](docs/architecture/04-development.svg)

使用 Cargo 构建；平台专属依赖与业务技能留在宿主。可选 Lua 执行器按需集成。当前没有实现或验证这些构建接入。

## 职责边界

- 核心负责目标推进、上下文、工具协议、技能调度、验证编排和恢复机制。
- 宿主负责界面、授权、生命周期、设备连接、具体工具、存储后端及业务验证规则。
- 核心不包含平台 SDK、硬件驱动、应用包名、设备发现或业务脚本。
- 上下文管理处理消息、工具说明与证据引用；不要求工具结果必须是手机页面或截图。
- 验证规则由宿主注册；核心编排验证并管理状态，不内置业务成功判据。
- 状态快照与事件通过接口交给宿主保存；不绑定文件路径、文件系统或数据库。

## 接入示例（外围宿主）

电脑应用、鸿蒙应用和 ESP32 固件均可作为宿主，分别提供网络、工具、存储与调度适配。平台差异仅出现在适配实现中，核心不判断当前平台。手机理财助手是首个学习场景，其业务技能、设备连接、授权和报告展示由手机助手工程负责。

依赖方向：`宿主 / 平台适配 → core 公共接口`。核心通过宿主注入的抽象接口请求能力，不反向引用宿主工程。

## 单次请求的 token 用量

`Model::reply()` 返回 `ModelResponse { reply, usage }`。`usage` 是可选的 `TokenUsage`，记录服务端报告的本次输入与输出 token 数；缺失时为 `None`，不冒充零。

`run()` 保留原有入口；需要观察用量时使用 `run_with_usage(..., |usage| { ... })`。每次成功解析模型回复后、执行工具前通知宿主，因此后续失败不会丢失已通知的用量。当前不累计会话费用、不持久化，也不据此改变字符预算。

OpenAI 适配器将 `usage.prompt_tokens` 和 `usage.completion_tokens` 转换为核心字段；存在但格式不正确的用量会报错。缓存或推理明细暂不单独拆分。桌面 `real_model` 程序打印每次调用的用量。

文本 token 粗估通过 `agent_core::context::estimate_tokens(text)` 使用，实现位于 `crates/core/src/context/token.rs`。参考 OpenCode 的 `Math.round(text.length / 4)`，使用 UTF-16 长度以保持与 JavaScript 一致。这不是实际 tokenizer，短文本可以得到 0，中文可能低估；已用于增量预测与可选 token 预算检查。

`context::ContextUsage` 保存最近一次实际用量与消息位置。使用 `run_with_context()` 时，runner 在助手回复入历史后、工具执行前更新基准；预测值为上次输入加输出，再加新增消息粗估。首次或用量缺失时，桌面宿主通过模型协议适配层估算实际发送的消息和工具定义（含参数 schema）。通过 `set_input_budget(Some(limit))` 开启请求前 token 预算检查，默认关闭。跨次调用复用同一个 Session 及其 usage；修改已有历史、工具或模型时须调用 `reset()`，不能将旧会话的基准用于新会话。桌面程序打印预测与实际输入供比较。

## 模型容量与输入预算

上下文按四个职责拆分，由 `context/mod.rs` 统一导出：

| 职责 | 文件 | 当前实现 |
|---|---|---|
| 组装 | `assembly.rs` | 借用完整消息和工具，runner 通过统一入口取得本轮输入 |
| 计量 | `usage.rs`、内部辅助 `token.rs` | 用量基准、增量预测、文本粗估 |
| 预算 | `budget.rs` | 字符预算与可选 token 上限检查 |
| 压缩 | `compaction.rs` | 模型摘要、边界校验，保留原始历史 |

为保持现有调用兼容，`ContextUsage` 暂时持有 `TokenBudget`，原有设置与检查方法委托预算模块执行。预算模块的 `ModelBudget::new(model, requested_output, margin_percent)` 通过 `Model::limits()` 查询一次容量，保存容量、输出预留、安全余量与输入上限。切换模型或策略时重新创建；用量检查不会重新查询容量。

上下文压缩位于 `context/compaction.rs`。runner 在请求超预算时触发内置模型摘要流程，保留近期上下文与完整工具配对，支持当前任务内的旧工具批次摘要；缩减后的请求通过预算检查后，由 runner 将摘要和覆盖边界写入会话。原始历史保持不变。`ContextCompressor` 仍作为独立扩展接口保留。

桌面宿主启动时，以输出预留 4096、安全余量 10% 创建 `ModelBudget`。预算模块通过 `Model::limits()` 获取容量并计算输入上限。桌面 `HttpModel` 负责查询同一服务的 `/models`，协议适配层读取 `context_window`、`max_output_tokens`；这些是服务扩展字段，缺失或无效时明确报错，不猜测容量。

预算模块将输出预留限制在模型输出上限内，保存计算结果供后续复用。宿主将该输出预留应用于请求的 `max_tokens`，并把输入上限配置到 `ContextUsage`；每次请求前仍检查预测用量，超限保留历史并停止。切换模型或修改策略时需要重新创建预算，并重置旧用量基准。预测不是实际 tokenizer，不能保证服务端绝不超限。

`Session` 由宿主持有，包含 `messages` 和 `usage`。`run`、`run_with_usage`、`run_with_context` 均接收 `&mut Session`；后者不再单独接收用量状态参数。修改历史、模型或工具后需调用 `session.usage.reset()`。会话 ID 与可选保存由下述 `SessionManager` 提供；底层 run 不直接调用存储。

### 会话存储接口

`SessionStore` 由 core 的会话模块定义、宿主实现：`save(key, &session)` 保存完整消息历史，`load(key)` 返回会话或 `None`，存储失败返回错误。存储 key 独立于进程内会话 ID，可由宿主指定。恢复时重建默认用量状态，并重新配置预算；不盲用旧模型的用量基准。`SessionManager::with_store(store)` 注入宿主实现，未注入时仍为纯内存行为。`create_session_with_key(key, system_prompt, input_limit)` 使用稳定 key，同一管理器拒绝空 key 或重复 key；`create_session` 自动分配 `session-N`，该默认 key 不适合作为跨进程业务标识。

### 通过 ID 继续会话

运行检查点：追加用户消息后先保存，成功后才进入模型循环；循环返回时再保存一次，覆盖成功、模型错误、轮数上限和取消。首次保存失败则不调用模型；结束保存失败保留内存历史并返回存储错误，若执行也失败则同时报告两者。`restore_session(key, input_limit)` 调用 load，缺失返回 None，成功后清除旧用量基准并应用当前预算。尚不在工具循环内部保存；崩溃可能丢失本次运行进度。流式文本可能已显示，最终保存失败仍应由宿主标记错误。手机宿主已注入文件存储，在初始化各 agent 时尝试恢复。

`SessionManager` 先提供内存管理：`create_session(system_prompt, input_limit)` 创建并返回 `SessionId`，`run(id, input, model, tools, max_turns, budget)` 追加输入并执行，`get_session(id)` 只读查询记录。宿主不再手动维护消息；底层接收 `&mut Session` 的接口继续保留。

ID 仅在所属管理器生命周期内唯一，不能跨管理器混用，也不是持久化 ID。当前支持可选保存与显式恢复，不自动删除、并发或检测模型与工具切换。同一会话应保持相同模型和工具。桌面真实模型示例运行两轮：先调用模拟页面工具，再依据保留的历史回答追问。

### Windows 交互聊天

双击仓库根目录 `chat.cmd`，或在 PowerShell 执行 `./hosts/desktop/chat.ps1`。启动脚本读取当前用户 `~/.config/opencode/opencode.json` 的 `vol` 配置，使用 `zhipu/glm-5.4`，仅向子进程传递凭据，不打印或复制密钥。需要本机 Rust 工具链和可用网络；启动时 `cargo run` 自动增量编译。

输入一行文字并回车发送，`/new` 开启独立会话，`/exit` 退出。当前为流式文字聊天，不配置工具；会话只在内存中，关闭窗口后不保留（桌面端尚未接入存储）。需要其他模型时可自行配置三个 `MODEL_*` 环境变量，直接运行 `cargo run -p agent-desktop --bin chat`。

架构图中的会话管理已具备内存创建、查询与按 ID 运行；原始历史存于 `Session.messages`，用量状态仍由 `Session.usage` 持有。压缩记录已实现：将摘要与覆盖范围单独记录，不覆盖原始历史。存储接口已接入运行边界和工具/压缩检查点；鸿蒙文件后端和显式加载恢复已实现。图中的黄色虚线用于标识接口或预留能力；具体实现状态以代码和上述说明为准。

模型接入中的流式目标结构：HTTP 接入读取响应字节，共享 SSE 解析器拆出事件，模型协议适配层解释事件中的厂商 JSON，再转换为 core 的统一事件。SSE 解析不绑定 HTTP 客户端，也不放入 core；当前已接入文本流式链路。SVG 将三者并列为模型接入的内部组成，不增加运行数据流箭头。

### 同步文本流式输出

`Model::stream(messages, tools, on_text)` 在同步调用期间发送文字增量，最终返回完整 `ModelResponse`。默认实现调用非流式 `reply()` 并回调一次；共享 `HttpModel` 覆盖为真实 SSE，桌面与鸿蒙均复用。`run_stream` 和 `SessionManager::run_stream` 将回调传给模型并转交宿主，完成后才记录完整回复与实际用量。断流时显示过的文字不可撤回，但不会作为完整助手回复写入历史。

共享模型接入使用不绑定 HTTP 的 `eventsource-stream` 解析 SSE 字节事件；OpenAI 适配层的 `streaming::ResponseStream` 只解析事件 data 中的模型 JSON。请求启用 `stream` 和 `stream_options.include_usage`，只有正常 `stop` 与 `[DONE]` 后才提交回答。错误、截断和无效工具增量明确报错，不自动重试。桌面流式入口可传入工具列表；已有非流式工具闭环保留。共享接入通过 Tokio 异步 I/O 驱动 SSE，保留 core 的同步接口。网络等待可被取消，底层运行时持续驱动连接清理。

Windows `chat.cmd` 现在逐段显示回答；每收到一段都会刷新控制台。仍不支持取消和会话持久化。

### 流式工具调用批次

`ResponseStream` 按 index 分别累积每个调用的 ID、函数名和参数字符串；收到 `finish_reason: tool_calls` 及 `[DONE]` 后，复用完整回复解析器验证并返回 `ModelReply::ToolCalls(calls)`。core 使用原有循环执行工具、记录结果并再次流式请求模型。当前参数仍固定为 `{"input":"文本"}`，重复 ID、索引缺失、缺失 ID、非法参数或中断均报错，不执行残缺调用。`real_model` 演示使用流式工具闭环；交互聊天仍默认不配置工具。

鸿蒙流式展示：Rust `run_stream` → C ABI 字节回调 → N-API 线程安全函数 → ArkTS 文本增量。原生队列有界，Promise 在排队回调处理完成后结束；断流的部分文字标为未完成，core 不提交不完整回复。

### 取消一次运行

core 定义一次性 `CancellationToken`，由宿主持有并克隆给执行端。
`SessionManager::run_stream_cancellable(..., &cancel, on_text)` 将信号传入循环和
`Model::stream_cancellable`；宿主可从另一个线程调用 `cancel.cancel()`。
旧的 `run_stream` 入口继续可用。core 不依赖 Tokio、HTTP 或手机 UI。

循环在模型请求前后和工具执行边界检查信号，以 `CANCELLED` 错误返回。
中断的部分回答只用于界面展示，不作为完整助手消息提交；已经执行的工具结果和
配对记录保留。普通同步工具无法被强行打断，也不会自动重试。
模型接口的默认取消实现只能检查阻塞调用前后；具体接入必须覆盖它才能中断 I/O。

`agent-model-http` 的异步网络操作同时等待取消信号（约 20ms 检查间隔），
覆盖元数据、响应头和 SSE 正文等待；取消时丢弃活动请求/响应，让 HTTP 库清理连接，
保留客户端供下一次请求使用。此操作不保证模型服务立即停止生成或停止计费。
鸿蒙宿主已接入 Stop，Windows 控制台暂未提供停止交互。

### 核心工具批次

`ToolCall` 保存 ID、名称和文本参数；`ModelReply::ToolCalls(Vec<ToolCall>)` 表达一轮模型返回的调用列表。core 先记录整批调用，再依次执行并记录结果，用量每次模型回复只记录一次。空列表、空 ID/名称和批次内重复 ID 会在执行前报错。取消后剩余调用不执行，但补上取消结果，保持历史配对。协议适配层会把相邻调用合为一条 assistant 消息；非流式 JSON 响应支持多调用解析，并已用固定响应验证两次工具执行、结果回传和最终回答闭环。SSE 支持同一事件内多条调用和跨事件交错的参数片段，按 index 排序，整批校验通过后才交给 core。请求设置 `parallel_tool_calls: true` 允许模型返回多调用，实际工具执行仍串行。已用固定 SSE 事件验证完整闭环与断流拒绝；2026-12-25 在 Pura 70 上使用 GLM-5.4 实测，一批返回两次 `get_current_time` 调用，两个结果成功回传后显示 UTC 与北京时间。


## 最小长期记忆接口

`crates/core/src/memory/mod.rs` 独立于 session 和 context：
`Memory` 保存 ID 与事实文本；`MemoryStore` 由宿主实现 save/list/delete；
`MemoryManager` 校验非空 scope、ID、内容并调用注入的存储，错误直接返回。
scope 由宿主提供并负责隔离（如 user/agent），ID 也由宿主生成；同 scope、同 ID 保存为更新。

```rust
use agent_core::{Memory, MemoryManager, MemoryStore};

fn remember(store: impl MemoryStore) -> Result<(), String> {
    let mut memory = MemoryManager::new(store);
    memory.save("user/yangming", &Memory {
        id: "advice-preference".into(),
        content: "用户喜欢简短建议和一个具体行动。".into(),
    })?;
    let saved = memory.list("user/yangming")?;
    assert_eq!(saved.len(), 1);
    memory.delete("user/yangming", "advice-preference")?;
    Ok(())
}
```

已提供契约、管理器与固定记忆上下文；鸿蒙宿主已实现 create_memory/update_memory 工具与独立文件存储；
也不自动抽取、检索或推断时效。原始会话仍由 SessionStore 保存，不写入该模块。


### 固定记忆接入上下文

宿主调用 `MemoryManager::list(scope)` 后，将结果传入 `run_with_memories`。
core 按 ID 稳定排序，在开头的 system 指令之后插入一次标记为参考数据的 user 消息，
该消息仅属于请求，不追加到 `Session.messages`，也不进入 SessionStore。
字符和 token 预算均检查包含记忆的完整输入，协议适配层也看到同一份输入。

每次 run 使用一份记忆快照，下次调用加载新快照即可更新或移除；空列表不插入。
同步及可取消流式入口均已支持；鸿蒙宿主按用户轮次加载固定记忆，并提供 create_memory/update_memory 工具。
因固定记忆可能变化，该入口在运行前后重置用量基准（保留预算），
本次工具循环内仍复用服务端用量；跨次 run 暂重新估算，后续可按记忆版本优化。


### 工具执行接口

`ToolHandler::execute(&mut self, arguments)` 是 core 定义的通用执行接口，
不感知记忆存储等依赖。`Tool` 持有名称、描述和 `Box<dyn ToolHandler>`；
宿主实现 handler 并注入，函数及有状态闭包也可直接实现该接口。
runner 和 SessionManager 接收 `&mut [Tool]` 以调用有状态 handler；
模型及协议适配层仍只借用 `&[Tool]` 读取元数据。
鸿蒙宿主的记忆工具 handler 通过此接口调用自己的文件存储，core 不感知具体实现。

模型输入中的固定记忆包含 ID 与内容；create_memory 由宿主生成 ID，update_memory 必须引用当前 agent 已有 ID，不存在时拒绝而不插入。


### Tool failure recovery

Core records handler `Err` values (and unknown tools) as paired tool results,
then asks the model for its next action. The model may correct arguments or
choose another tool; core does not blindly replay a failed action. The model
turn limit bounds recovery attempts. The protocol adapter serializes failures
as structured tool content (`ok: false`, `error`). Cancellation, invalid tool
call batches, context-budget errors and model request failures stop the run.
`ToolHandler` returns `ToolError::Recoverable` or `ToolError::Fatal`. Recoverable
errors return to the model. Fatal errors stop the run and skip remaining calls
in that batch, recording a paired error result for each skipped call. Earlier
successful results remain in history. Cancellation remains separate. Convenience
function/closure handlers returning `Result<String, String>` classify errors as
recoverable; implement `ToolHandler` to explicitly return a fatal error.


### Minimal context compaction

When a request exceeds its configured budget, core uses the injected model to
summarize older context with tools disabled. It first summarizes completed older
user turns. If none remain, it can summarize completed tool batches inside the
current task, retaining a recent suffix of whole batches (target: 15,000 estimated
tokens, capped at one quarter of the session input budget). At least the latest
batch remains intact, even if it exceeds that target. Boundaries never split a
parallel tool-call/result batch. The summary preserves the objective, constraints,
progress, outcomes and next steps; earlier observations may be stale.

Summary generation consumes one model turn and is not streamed to chat. Its
request and the rebuilt context must both fit their budgets. When the original
summary request exceeds its budget, a bounded fallback builds
a labelled text transcript, shortening fields at Unicode character boundaries
(2048, 512, then 128 characters). It can omit older complete message/tool groups,
but retains the latest group, user objectives and previous summary. Truncation
and omissions are explicit; partial JSON is never sent as a real tool result.
Every candidate is checked against character and model token budgets. Model
estimation failures are propagated, not treated as overflow. If the minimum
request or rebuilt context cannot fit, it stops without installing the candidate.
No chunked summarization is implemented. This borrows OpenCode's summary-plus-recent-
context approach, not its complete V2 implementation.

Model integrations classify failures through `Model::error_kind` (default:
`Other`). On a `ContextLimit` rejection, runner may compact and retry once per
run, within the existing loop limit. A second rejection, cancellation, unrelated
failure, or already-emitted streaming text stops recovery. Only the rejected
model request is retried: previously executed tools are never replayed. A failed
compaction candidate does not replace the existing summary. If nothing can be
compacted, the original rejection is returned.

The shared HTTP integration recognizes explicit OpenAI-compatible context-limit
error codes in HTTP 400/413 JSON bodies (bounded to 64 KiB). It does not guess
from arbitrary error prose or treat every 400/413 as context overflow. Other
provider-specific codes and in-stream error events are not yet classified.

`Session.compaction` stores a summary and an exclusive `covered` message index.
Original `Session.messages` are retained. Requests use leading system instructions,
the summary, and the uncovered history (plus host-supplied memory references).
Later summaries combine the previous summary with additional older turns.
Core accepts a summary only after rechecking the reduced request budget and
resets usage estimation when the request shape changes. Invalid summaries or
failed requests do not replace the previous compaction. Hosts that edit existing
history must clear compaction and reset usage. The Harmony session store persists
the compaction alongside the full history.


### Run sequence: session, context, model and tools



Runner coordinates execution and owns updates to the session. Context receives
explicit history and compaction inputs from runner; it neither fetches sessions
nor writes them. Model and tool implementations are injected by the host.
SessionManager invokes the injected store before a run and at its end, including
after a run error. Runner additionally checkpoints the full tool-call batch
before executing its first tool, each individual result before the next tool,
and every accepted compaction update before the next model request. A checkpoint
save failure stops execution; the final boundary save is still attempted so
in-memory progress is not silently discarded. These saves use the existing
injected SessionStore; standalone runner functions have no persistence backend.

A recorded call without a result has an unknown outcome after a crash. Both
managed and standalone runs reject unresolved history instead of replaying the
call or sending an incomplete interaction to the model. A human/host must
reconcile actual device state first; automatic reconciliation is not implemented.
This does not provide exactly-once effects: a crash can happen after execution
but before saving its result. Durability and atomic replacement remain the
store implementation's responsibility. Cancellation, invalid calls, failed budget checks or model errors can
stop the flow; a failed compaction candidate does not replace the saved summary.
Text callbacks deliver streaming output to the host (omitted from the diagram).
Original history remains intact when summaries change the model request.
