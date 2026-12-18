# Reeflat 总体架构

## 产品边界

Reeflat 是把个人数据管理、可视化组件和 AI 结合起来的本地优先个人工作平台。数据归于可控空间，插件采集与整理数据，组件负责呈现；AI 只能在同一权限边界内协作。笔记、任务是这条链路上的内置应用示例。平台拥有工作台、设置、扩展管理、授权、数据空间、同步和备份恢复；业务由插件实现。无业务插件也必须能打开空工作台、设置和设备管理。

- **已发宿主**：Windows、Android 和 Docker/浏览器。Android 使用 arm64-v8a 独立应用，启动前检查当前 WebView，要求 Chromium 114+。
- **已实现、按场景验收**：三端已有同步实现；真实中枢的增量同步、恢复和跨设备一致性仍以对应场景的验收结果为准。存在实现不等于所有环境都已验证。
- **预留平台**：macOS、iOS、鸿蒙保留宿主能力和桥接边界，不列作可下载客户端，也不实现空框架。

## 分层

- 共享 Web：React/TypeScript/Vite。负责 DOM/CSS 布局、输入、呈现和交互，不直开数据库。
- Windows：Tauri 2 管理无框窗口、托盘、原生通知和空间索引。系统 WebView2 运行共享工作台。每个打开的空间独占一个 Go 内核。受限宿主桥核对窗口和会话身份。Rust 保持回环 HTTP/MCP 监听，托盘可卸载并重建 WebView。
- Capacitor：Android Web 资源、Kotlin/Java 系统桥及 gomobile 嵌入式内核。无网络仍可编辑，用户无需安装 Node 或 Go。
- Go Kernel：Root、四库、受管文件、授权、唯一操作目录、插件执行、后台任务、同步和恢复。
- Docker：Go 与同源 Web 资源；完整版默认内置中枢，浏览器经认证 HTTP/事件通道访问，同机无需另启中枢。独立无界面中枢保留为单独部署选项，不挂载工作台 Root，不假造客户端系统能力。

## 唯一调用面

UI、内置与第三方 SDK、HTTP、CLI、MCP 和 AI 共用操作目录、处理器和授权。桌面内部走受控本机消息，移动走原生桥，浏览器走认证网络适配；传输不生成另一套业务路由。

Windows 本机 HTTP/MCP 按空间显式启用，使用 DPAPI 保护的空间令牌、独立端口和同一 Broker；凭据管理与授权签发仍仅在本机界面。统一 /mcp 提供平台/插件分层发现和调用，/mcp/plugins/<key> 从该插件声明产生工具；HTTP 方法和 OpenAPI 同样来自实时操作目录。导出必须具有对应 providedApis/transports 声明；内置与第三方没有另一条注册通路。

服务与可视组件挂载分离，但不脱离软件：Windows 关闭所属空间窗口即停止该 Root 的接口、内核与后台任务，最后一个窗口关闭后退出。通用设置可选择最小化到托盘，此时窗口/Host 仍存在；不另建关窗驻留服务，--api-only 拒绝执行。未切换工作台或未挂载某插件 View，不影响其声明 API、区间任务和作业的注册及按需运行。没有界面的原生选择/菜单等交互明确返回不可用，不自动确认或绕过授权。文档页使用本地 Swagger UI，业务目录和 Schema 仍要求空间令牌，仅静态认证页面可匿名打开。可信宿主管理 Broker 不能原样暴露给匿名网络。远程网络请求必须绑定已验证账号、设备、空间及会话，本机接口的可信令牌只授予所属 Root 的用户调用权。所有权过滤发生在 count/sort/limit/cursor 之前，撤权使旧操作、订阅、游标和缓存失效。

## AI 助理

每个 Root 的 Go 宿主持有一个助理服务。内置 assistant 提供工作台组件和对话界面。设置、助理组件与抽屉使用受信任宿主的 `platform.agent.*` 操作。

Eino ADK 运行 Chat Completions 与 OpenAI Responses 模型。业务操作通过原生 Tool Call 进入 Broker。高频工具覆盖笔记、日历、任务、日记和灵感胶囊。通用工具先列出获授权插件和平台能力，再读取操作的 Schema 与安全级别。传输和回执操作由内核处理。Broker 按 Root、Profile、安装身份、操作授权和环境核对调用。内置助理与外部 HTTP/MCP 共用设备插件接口开关。平台助理操作需单独授权。撤销接口访问会取消当前轮次。常规插件依赖使用声明授权。本机服务开关控制监听。

会话批准模式参考 Gemini CLI 的分级规则和 VS Code 的会话权限。请求批准在写入前显示计划。替我批准自动批准内置接口的常规写入。完全访问直接执行已授权的操作。降低档位会取消正在使用更高档位的轮次。提高档位对下一轮生效。发送时核对会话的批准档位。 [Gemini CLI 权限规则](https://geminicli.com/docs/reference/policy-engine/) · [VS Code 会话批准](https://code.visualstudio.com/docs/agents/run/approvals)

外部 Agent 凭据绑定空间、设备、目录及批准档位。HTTP 和 MCP 共用助理批准记录。执行前复核凭据、接口授权和版本。相同外层请求返回原回执。调整档位时签发新凭据。详见[外部 Agent 会话](PLUGIN_SDK.md#外部-agent-会话)。

手工和自动批准共用确认记录与执行路径。每项动作先保存参数指纹和 UUIDv7 请求。需要预分配的实体 ID 同批落盘。Broker 按原契约校验并提交。重复批准读取原计划。Unknown 通过原请求回执核对。回执若含恢复副作用，只能在原动作授权下调用。界面逐项呈现执行结果。

每个供应商保存一份连接配置。旧模型配置沿用原 ID、密钥和代理。平台用供应商的模型接口发现候选。候选只在设备内存保留。模型配置只保存用户勾选的模型。拉取、测试连接和对话共用连接配置。默认模型与会话选择均记录供应商和模型 ID。平台优先读取供应商返回的思考档位。没有明确档位时按模型族和能力标志推导。模型配置可显式覆盖档位，包括不提供思考选项。平台按模型协议传递所选档位。OpenAI Responses 工具上下文留在当前轮次。

会话、草稿、确认计划和默认偏好属于本设备。会话按页读取消息。发送在同一次提交中保存消息并清除对应草稿。分支保留原会话和回执。重新生成在原会话更新回复并保存旧版本。重新生成和分支首轮只生成回复。用户可逐条启用偏好同步。平台以原 UUIDv7 和 Shared CAS 保存偏好。撤出时保留本机副本。同步仅使用标准 Shared Codec。API Key 使用 Windows DPAPI、Android Keystore 或 NAS 的设备保护层。原始流式片段、执行 trace 和 Eino 断点留在设备。断点含框架版本与密文。确认及回执核对独立读取 Reeflat 记录。

`run.events` 按序号返回增量和状态快照。Windows 本机 HTTP 服务与 NAS 通过认证的 `POST /api/agent/events` 推送相同结构。Android 通过非阻塞原生桥拉取。停止生成取消模型请求。关闭 Root 停止该助理服务。

## 扩展与执行

内置源码位于 plugins/<key>/，随软件构建为可信代码块和资源，允许直接挂载及开发期热加载。第三方包由作者构建 HTML/CSS/JS/静态资源与清单，用户无需工具链。双方共用唯一身份、注册、SDK、权限、实例策略和数据生命周期；不能自报 builtin 或覆盖同名来源。

纯逻辑服务无需 View。声明贡献和激活条件，运行器提供有界执行、取消、代次和资源回收。第三方前端隔离承载；普通 Worker/iframe 不自动证明完整隔离，不能获得任意路径、SQL、Node 系统 API 或签名密钥。

模块启停、卸载不删除数据。共享包选择可恢复用户已开启的插件，但安装和同步包不授予原生授权或可信内置身份；失败激活保留包和数据，不绕过准入。

环境统一区分 backend（含 docker）、frontend（含 browser-desktop/browser-mobile/service）和实现能力。插件、View、Operation 的 environments 声明由同一 Broker 执行，SDK 的 getEnvironment() 调用 system.environment；Docker 的 linux OS 不代表具备 Linux 桌面。Launcher 仅展示当前可用的来源与启动目标，保留其他设备的原数据和偏好。

Docker 工作台与 Windows 共用 Web 构建、组件、编辑器、主题和弹层。第三方 Web 资源通过当前 View 租约读取，在不含宿主密钥的 opaque sandbox 中运行，经有界 MessageChannel 调用原 Broker；同源受认证的 /api/views/render 只承载隔离文档，不提供新业务权限。多客户端可同时挂载同一组件，心跳和超时只影响会话租约。

## 启动和性能

首屏恢复当前 Root 的可见模块。首次访问时再激活其余模块和资源。普通切换复用已挂载 View。重型解析、索引、派生刷新与同步在后台执行。前台写入等待本机持久提交和回执。

工作台使用自由布局 Workspace/Canvas/Panel，标题可隐藏；设置为预制平台页面，入口置于侧栏底部工具行；顶部横向标签分组，不进入工作区组件注册或布局编辑。共享 Markdown 编辑器复用一个引擎，full/compact/input 是默认配置；模式、工具通过公开 options 参数按场景组合，原生视图/表单传 editorOptions，不按组件复制引擎或增加档位。

## 数据和同步

一个用户选择的目录是完整 Data Root。取得有效 Root 前不启动业务。应用级保存目录索引、当前选择、窗口行为、本安装界面偏好和运行策略。Windows 在用户配置目录的 `workspaces.sqlite` 保存应用设置。Android 使用应用私有安装目录的独立库。NAS 页面按浏览器来源保存界面偏好。NAS 容器的运行策略归持久安装目录。浅深外观模式随应用安装或浏览器来源保存。空间主题和主题包继续随 Shared 收敛。Windows 界面缩放随安装保存并同步到所有空间窗口与原生 View。Windows 登录项由正式包读取系统实际状态，启动后执行应用的空间选择策略。各空间独立持有业务数据、授权、令牌和同步绑定。不同空间可同时运行。database/plugins/themes/files 为四个主目录。core/state/index/runtime 是可靠性边界，不是按插件机械分库。业务实体为稳定 UUIDv7；Notes 使用唯一 Markdown 正文，其余结构化业务通过受验证 typed 计划访问。

所有业务先在本机提交。Docker 和桌面托管复用同一中枢处理器。数据中枢裁决实体增量。S3 中转以端到端加密传送逐作者签名流，在本机确定性合并。对象按摘要传送。游标只推进到可读发布点。数据中枢支持局域网与远程双路由。S3 加速在核对 S3 发布和摘要后读取同伴密文。每个 Root 可关闭同步，或启用数据中枢与 S3 中转中的一种。切换阶段和身份均持久化。组件只接收受影响的域和实体。设备私有范围留在本机。详见 [数据](DATA.md) 和 [同步](SYNCHRONIZATION.md)。

实际运行能力由宿主环境及授权决定。公开接口按当前插件声明和环境能力提供。

## 广播、变更订阅与通知机制评估

接口请求当前结果或执行业务操作。变更订阅刷新已提交的授权投影。两者共用安装身份、权限和数据所有权。

### 当前源码能确认什么

- [watchApi 与 subscribeEvent](../sdk/plugin/index.d.ts)已经分别提供授权读结果订阅和有序、有界的事件订阅；[watch_api.go](../kernel/catalog/watch_api.go)注册 api.watch、api.event.watch、api.event.publish 等操作。提供者需声明 api.changes.publish，消费者需声明对应 apiDependencies；不是任意插件互相发送对象。
- [backgroundHub](../kernel/catalog/watch.go)属于当前 Root 的 Host，集中持有订阅、队列、区间任务与作业。watchApi 可在已提交 State（含 Shared Apply）改变后重读授权投影，不需要反复加载可视组件。事件回调保留只读上限，运行时/授权撤销会关闭订阅。当前事件只存在内存中，没有历史回放或提交回执，不能当作持久消息日志。
- [任务声明](../plugins/tasks/plugin.json)通过 api.changes.publish 与公开 schedule 读方法提供精简日期、完成、回收及修订投影。watchApi 在既有提交钩子上重读；任务不另发一份可能与事务失配的成功事件。ordinary/recurring notificationSources 由同一 backgroundHub 调度，与 View 无关。受影响来源有界重算，设备暂停投递时继续登记。
- 同一 Broker 注册 platform.events.subscribe/next/close，初始快照后有界等待已提交变化，HTTP 与 MCP 均可调用；目录和 OpenAPI 标明 watchable。POST /api/events 只是这三个方法的受认证 SSE 适配，Windows 与 Docker 共用语义。当前不实现 MCP 协议原生 subscriptions/listen，不承诺持久事件回放。

### 研究依据与选择

Eugster 等人的《The Many Faces of Publish/Subscribe》（ACM Computing Surveys，2003）把发布/订阅的价值归纳为通信双方在身份、时间与执行同步上的解耦。对 Reeflat 的含义是：任务发布事实，日历声明兴趣，平台负责路由与授权；任务不用知道日历是否打开，也不直接向日历内部数据写入。[论文原文](https://systems.cs.columbia.edu/ds2-class/papers/eugster-pubsub.pdf)

成熟系统会区分临时分发和可靠消息。NATS 官方文档说明：Core NATS 的消息只交给当时在线的订阅者；JetStream 增加持久化与重投递。Reeflat 不需要为了本机插件安装一套 NATS/Kafka，而应借鉴这种可靠性分层：界面失效通知可合并，持久聚合与提醒不能依赖一次内存回调。[NATS 消息语义](https://docs.nats.io/concepts/jetstream)

业务写入成功、发事件失败是双写问题。AWS 的 transactional outbox 方案强调原子记录、提交顺序与消费幂等。若日历要维护持久投影，应先评估能否复用既有事务/因果提交日志和 Shared Apply 提交钩子；确有需要时在同一可靠性边界中记录可重放变更，不新建另一份任务正文或第二权威。[事务 Outbox](https://docs.aws.amazon.com/prescriptive-guidance/latest/cloud-design-patterns/transactional-outbox.html)

CloudEvents 1.0.2 将事件身份、来源、类型与载荷分开；可以借鉴其语义，不必把整个规范或服务器搬进本地平台。持久事件需要可去重身份、事件/Schema 版本、来源安装身份、所属空间及实体修订；全局排序、事件时间与任务日期不能混为一谈。[CloudEvents 稳定规范](https://github.com/cloudevents/spec/blob/v1.0.2/cloudevents/spec.md)

WebSocket 是传输方式，不解决权限、提交可靠性与补偿。浏览器这种主要由服务器向客户端推送的场景，优先评估受认证的 fetch 流或既有 MCP Streamable HTTP；SSE 的重连与 Last-Event-ID 也只有在服务端确实保存可校验游标时才有恢复意义。当前 Bearer 认证不能把令牌塞进 EventSource URL。双向高频通信有实测需要时再评估 WebSocket。[WHATWG SSE](https://html.spec.whatwg.org/multipage/server-sent-events.html)、[MCP 订阅规范](https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/specification/2026-07-28/basic/patterns/subscriptions.mdx)

插件后台逻辑与 View 的分离也可参考 VS Code 的激活模型：扩展可由启动、命令或其他事件激活，不要求先打开其面板。Reeflat 应继续让声明与调度随 Host 可用，服务按需激活，不能为了后台可用就启动所有编辑器和可视树。[VS Code Activation Events](https://code.visualstudio.com/api/references/activation-events)

### 建议的工作流与边界

```mermaid
flowchart LR
  A[任务 UI 或公开 API] --> B[原有 Broker 与事务提交]
  B --> C[平台授权变更分发]
  C --> D[日历授权读投影]
  C --> E[受控通知调度]
  C --> F[已授权网络订阅]
  D --> G[日历显示或自身可重建索引]
  E --> H[统一通知记录与平台投递]
```

1. **复用既有能力做窄闭环。** 插件服务通过 apiDependencies 与 watchApi 订阅任务 schedule/read/query 等已声明读操作；schedule 可按 taskId 读取单项，或分页初始化当前任务。展示层收到变化更新投影，不扫描每个组件，不直接读取任务数据库。主动 publishEvent 仍适用于临时事件；未新增 providedEvents 清单或第二个注册中心。
2. **业务事实在提交后产生。** 日期修改、完成/取消完成、删除、撤销和同步落地均需覆盖。失败、回滚或 Unknown 不能先广播成功。回调发生时再次验证授权和当前实体修订；删除/权限变化也要清除旧投影。多设备并发沿用现有因果版本，局部游标不能冒充跨设备全局时钟。
3. **分清投影与持久作业。** 纯显示可以从当前授权快照重建；持久统计需要补齐提交游标、去重与重建。现有订阅回调只读，不能借广播获得写权限；若要持久化日历自身索引，应规划由平台触发、权限单独校验的受控作业，而非在回调中直接提权。具体扩展尚未实现。
4. **通知使用专门契约。** 插件贡献既有 notificationSources，平台统一核验完整投影、当前安装与提交代际，再协调设备设置、定时、取消、去重、原生投递和已读。runtime.notification_jobs 独立保存排期代际、归属目标、投递结果与阅读时间。取消或读过不会覆盖投递结果。先落盘 dispatching，再由可信系统端认领；完成/改期/撤权会在认领前再次核对。投递结果丢失与冷开未完成认领记 unknown，不自动重发；系统 accepted 仅代表提交/显示，不能当作用户已读。冷开先接收 Android 独立投递回执。软件停止期间其余过期提醒记 missed，不集中补发系统通知。
5. **有界队列与恢复。** 外部订阅限每 Root 8 个，句柄绑定当前提供者安装与 HTTP/MCP 传输，空闲两分钟过期；next 最长等待 10 秒，合并为最新快照，原 sequence 可重复读取。断线/退役重新订阅读取快照，Last-Event-ID 明确拒绝，不能冒充历史回放。通知每提供者至多 256 条当前意图、单 Root 至多 4096 条保留记录及 32 MiB；过期且已处理或已撤销的记录分批回收。未知投递在发生实例退出有效期前保留去重依据。超限或损坏保留有效数据并报错。订阅、排期和投递账本均为本机派生数据。
6. **所有通信受统一权限控制。** 发送者身份由平台绑定，订阅先核验 apiDependencies 和正向读取权限，回调前重新检查；载荷不携带私有 Root、SQL、秘密或其他插件未授权内容。默认广播给明确的授权订阅者；不向所有插件散发完整任务。
7. **生命周期跟随软件。** Windows 关闭所属空间窗口即停止它的 Host、任务和接口；最小化到托盘仍是软件运行。未切换工作台、未挂载组件不影响已声明服务。Docker 以容器内应用进程为生命周期，关浏览器标签页不是退出容器。Android 使用系统计划闹钟。各端均无常驻前台服务。

### 首轮实现与验收边界

通知策略由安装级可信宿主持久化。它以 CAS 和单调版本覆盖该安装的所有 Root。Windows 主进程更新索引库，并把策略推送给各空间及原生网关。Android 在应用设置库保存策略，通过系统渠道投递。Docker 在容器持久目录保存策略，使用活跃标签的同源去重提示。策略缺省关闭。重开只提交生效后的提醒。各端用短期令牌路由系统点击。打开目标前复核账号、空间、安装与实体读权限。

Android 从已核对的排期导出未来 48 小时内最多 16 个时间桶。同一 15 秒内合并，单桶最多 32 条。应用退到后台后，系统闹钟可在息屏及正常进程回收后投递。独立接收器只读安装私有索引。系统通知固定使用私密的通用预览。前台认领与后台接收共用排期撤销及去重。接收器先记 unknown，再提交系统。下次进入应用时，内核按原时刻对账。系统在首次解锁后恢复排期。精确闹钟授权决定是否使用不精确调度。强行停止后需要重新打开 Reeflat。同步空间的后台计划沿用最近有效的 24 小时窗口。计划过期后静默，恢复同步后刷新。系统空闲配额和设备策略仍会影响送达时刻。

Windows 安装版与便携版使用 `app.reeflat.desktop`。开发版使用 `app.reeflat.desktop.dev`。通知注册沿用当前宿主的 AppUserModelID。窗口关闭时撤销通知。

任务改期、完成、撤销与回收共用提交后的失效通知。无 View 的后台订阅沿用授权边界。Unknown 状态继续通过原请求核对结果。持久日历索引、历史事件日志和跨网络 exactly-once 尚未提供。
