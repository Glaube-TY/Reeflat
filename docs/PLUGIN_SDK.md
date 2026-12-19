# 插件、主题与公共 SDK

公共入口、访问边界和主题钩子的兼容承诺见[SDK 稳定边界](sdk/STABILITY.md)。

## 开放边界

宿主前端为 React；第三方作者可以使用 React、Vue、Svelte、TypeScript 或普通 JS。交付物是清单和 HTML/CSS/JS/静态资源；普通用户不安装开发工具。纯逻辑插件可以没有 HTML 或 View。

内置源码在 plugins/<key>/，随软件直接构建加载。第三方从 Data Root 动态安装。两者使用同一注册、身份、SDK、实例及数据生命周期，加载适配可以不同。内置更新保留 Panel/Workspace UUID、布局、配置、启停偏好和未保存输入，扩展目录无独立版本。一个插件可以贡献多个工作台 View。已有主组件保持 `main` 与默认入口，轻量摘要可独立添加。搜索、回收或应用目录仍在所属组件内打开。

新版内置模块遇到同名的已有用户安装时保留原安装、更新入口和存储方式。宿主先还原已同步的安装选择，仅为软件声明的可信前身接续内置身份。

## 声明与身份

包声明稳定机器 key、发行版本、最低软件版本、资源清单、执行入口、贡献、激活条件和数据形状。插件、主题和图标可提供可选的 description:{zh:string,en:string}，两种语言都必需、非空且每项最多 4096 UTF-8 字节；内容是纯文本，换行可保留。已安装目录从原声明返回 description，UI 卡片显示两行，详情显示全文；未提供时省略简介。此字段不授予能力或执行 HTML，沿用同一 platform.plugins.list 及其 HTTP/MCP 注册。唯一安装身份由 Host 绑定，运行 generation 可撤销。自报 builtin、同名 key、包 hash、Panel ID 或同步包不授予权限。

一个 key 只能有一个有效代码绑定。来源改变需要可信更新关系和用户确认；安装成功不等于激活成功。包、模块、View/Service/Operation 不创建平行注册库。

实例限制属于声明：当前 Workspace 中 null 表示不限、1 表示唯一、正整数表示上限。真实创建事务执行限额；Panel、执行实例、后台引用数分别管理。

## 作者声明文件

内置插件和第三方插件都使用 `plugin.json`。清单文法固定为 `format: 1`。禁止声明 `sdk`，也不能填 `null`。详见[版本演进准则](DEVELOPMENT.md#版本演进准则)。以下示例列出版本字段和可选应用图标。

```json
{
  "format": 1,
  "appIcon": "assets/app-icon.webp",
  "version": "1.0.0",
  "minAppVersion": "0.0.4",
  "dataSchemaVersion": 1
}
```

`version` 必须显式填写三段数字。`minAppVersion` 指定最低软件版本。两类扩展都必须显式声明此字段。格式为 `x.y.z` 或 `x.y.z-rc.N`。各段最多九位数字。非零数字不能带前导零。`N` 从 1 开始。正式版高于同版本预览版。

低于最低版本时，宿主保留安装记录和数据。宿主禁止加载与激活该扩展。旧清单、缺少最低版本或版本非法时也禁止加载。打包前请更新清单，勿直接修改已安装的包。

`ecmascript` 和 `none` 插件可声明 `dataSchemaVersion`。省略时默认为 `1`。显式值必须是 `1` 到 `9007199254740991` 的整数。宿主禁止降级写入。升级已有数据前须完成迁移。静态主题必须省略该字段。所有扩展都禁止填 `null`。

`storage.format` 固定为 `1`。它只标识存储表声明的文法。它与清单文法相互独立。

主声明还包括 `key`、`name`、`description`、`runtime`、`entry`、`environments` 和 `dependencies`。主题另含 `appearance`。

### 包展示字段

插件与主题共用 `plugin.json`。`DecodeExtensionPackage` 接受自用包。下列五个字段可省略。声明后必须通过结构和文件校验。`DecodeMarketplacePackage` 在同一解码流程中检查市场必填项。两套 SDK 均可调用 `pack(source, output, {market: true})`。

| 字段 | 市场 | 约束 |
| --- | --- | --- |
| `url` | 必填 | 仅接受 `https://github.com/<owner>/<repo>`。禁止凭据、端口、参数、片段和额外路径。此值只作声明。 |
| `author` | 必填 | 单个显示名或团队名。去首尾空白后为 1–80 个 Unicode 码点。禁止控制字符和双向控制符。 |
| `readme` | 必填 | 对象必须含 `"default": "README.md"`。可用 `zh` 和 `en` 指向其他 Markdown 文件。UTF-8，每份最多 64 KiB，合计最多 192 KiB。 |
| `appIcon` | 必填 | 静态 PNG 或 WebP 封面。边长 128–512 像素的正方形，最多 256 KiB。自用包也允许 SVG。 |
| `preview` | 可选 | 一张静态 PNG、WebP 或 JPEG。最多 768 KiB，长边不超过 2048 像素，总像素不超过 300 万。 |

市场要求 `name` 和 `description` 均含非空的 `zh` 和 `en` 纯文本。简介每种语言最多 512 个 UTF-8 字节。自用包上限为 4096 字节。正式 `version` 禁止前导零和 `0.0.0`。市场只检查 `minAppVersion` 的格式，允许高于当前宿主。

使用正斜杠分隔的包内相对路径。展示文件须非空且互不重名。禁止复用运行入口或主题运行资源。禁止动图和含 EXIF GPS 信息的 JPEG 或 WebP。打包器把原始字节数与小写 SHA-256 写入 `files`。展示文件合计最多 1 MiB，计入总量。ZIP 和展开内容各限 4 MiB。清单最多 128 KiB。除清单外，插件最多 128 个文件，主题最多 256 个。

宿主按上下文、安装身份与修订号读取封面。非活动项只允许读取声明的封面。安全模式拒绝非活动预览。封面独立于导航和操作按钮的语义图标。

- `manifest/views.json` 持有 `views`、`defaultViewKey`、`maxInstances`。组件 key 在插件内唯一，更新中保持稳定。
- `manifest/api.json` 持有 `operations`、`providedApis`、`apiDependencies`。各传输使用同一操作定义和处理器。
- `manifest/data.json` 可持有 `storage`、`collections` 和 `syncDependencies`。随软件编译的模块用 `storage` 声明数据库字段。插件用 `collections` 声明托管集合。
- `manifest/settings.json` 持有 `configuration`，定义设置项、标签与默认值。
- `manifest/services.json` 持有 `intervals`。只有周期调度时填写，运行入口仍在 `plugin.json`。
- `manifest/integrations.json` 持有 `entitySources`、`entitySourceIntents`、`calendarSource`、`notificationSources`，按已有 key 引用操作和组件。

没有对应功能时省略文件。现有完整单文件作者输入可直接打包，启用分文件时每个字段只声明一次。所有内置组件入口都使用 `src/views/<viewKey>.tsx`，包括 `src/views/main.tsx`。入口默认导出组件，由构建从声明核对并纳入包，运行入口沿用 `registerView`。打包在作者侧组装有效清单，并从交付资源生成 `files`。视图入口和资源路径仍相对打包输入根目录。安装使用发布包里的一份有效声明，校验结构、资源与大小限制。纯后台服务可只声明运行入口及所用操作或调度。

实体来源的 `records` 绑定可指向本插件的声明式记录类型或通用记录集合。同一内置插件可同时发布两种来源。通用集合按自身命名空间读取。宿主检查来源绑定和消费意图。

受信任内置组件可在实体来源的 `open` 中声明 `focus: true`。宿主沿用 `viewKey` 和已声明的读取 `operationKey`，核对当前实体与目标实例后，请目标组件定位实体。按已有组件实例导航，缺少目标时反馈不可用。

## SDK 入口与内置组件

逻辑插件使用 [根入口](../sdk/plugin/index.d.ts)，独立 View 使用 [浏览器接口](../sdk/plugin/browser.d.ts)。[封包器](../sdk/plugin/pack.mjs) 负责组装清单与资源摘要。[独立插件示例](examples/PLUGINS.md) 可在仓库外构建。

内置 welcome 按同一声明提供教程。组件行为见 [笔记](NOTES.md)、[任务](TASKS.md)、[记账](plugins/ACCOUNTING.md)、[日历](plugins/CALENDAR.md)、[文件夹](plugins/FILES.md) 和 [快捷启动](plugins/LAUNCHER.md)。

插件通过 `connectView()` 的状态读取 `language`。插件在自己的包内维护语言资源。SDK 只带通用控件的默认文案。

## 环境声明与检测

插件、views 中的每个 View、operations 中的每个方法都可声明 environments。各层限制取交集。宿主仍核验安装身份和 View 租约。省略表示不额外限制；已提供的数组不能为空，取值唯一且必须有效。

```json
"environments": {
  "backends": ["windows", "docker"],
  "frontends": ["desktop", "browser-desktop", "browser-mobile", "service"]
}
```

backends 支持 windows/linux/darwin/android/ios/harmony/docker；frontends 支持 desktop/mobile/browser-desktop/browser-mobile/service。某个 Windows 桌面方法可进一步声明 frontends:["desktop"] 与 capabilities:["system.desktop.open"]。缺少实现的能力不会因为声明而获得；不适用方法同时从发现目录隐藏并拒绝直接调用，UI、HTTP、MCP 和 SDK 共用这一检查。

SDK 根入口与 connectView() 均提供 getEnvironment()，调用已注册的 system.environment，返回 backend/frontend/os/architecture/capabilities。先按能力决定入口，再调用原 SDK 方法；不要按 UA、文件扩展名或 Docker 的 linux OS 猜测桌面权限。外部 HTTP 方法和 MCP 使用 service 前端，无窗口调用仍不能制造用户交互授权。

环境来源由宿主确定，Docker 启动显式 --backend=docker，浏览器前端只影响展示与能力限制。网页启动返回 client-required，由当前有用户操作的宿主浏览器打开；requested 仅表示已发起，不宣称外部页面完成。Launcher 在 Docker 只显示可用自定义网站，不删除从 Windows 同步的本地快捷项。Files 的 Windows 原生目录 View 保留数据并显示当前环境不可用。

参考 [SiYuan 插件声明](https://github.com/siyuan-note/plugin-sample/blob/main/plugin.json) 的后端/前端区分与 [环境检测实现](https://github.com/siyuan-note/siyuan/blob/master/app/src/util/functions.ts)，Reeflat 的实际字段以当前声明和类型为准。

## SDK 能力

公开实现位于 sdk/plugin/，类型由 index.d.ts、browser.d.ts 和 ui.d.ts 定义，执行入口为 index.js、browser.js 和 ui.js，封包入口为 pack.mjs。声明与实际处理器必须一致，示例只使用已实现能力。

SDK 通过统一 Broker 提供身份、受控自有文件/配置/typed 数据、公开操作、事件/watch、调度、通知、对话框和受限系统交互。空间信任第三方扩展后，已启用的插件可直接调用公开 SDK。插件无需逐项申请权限。宿主核验安装身份、运行代次和环境支持。只读调用不能写入。AI 委托审批和外部接口访问控制独立生效。

插件不持有 Root、SQL、Repository、密钥或授权签发器；跨插件只使用对方公开 API。数据读取先授权再 count/sort/page；写入执行 CAS 和原事务。Unknown 通过原请求只读查询，不盲重试。

### 统一文件与结构化存储

`saveData(data)` 默认 JSON 保存到 files/<pluginKey>/data.json；`saveData(path, data, options)`、`loadData(path, options)`、`lookupData` 和 `removeData` 支持命名文件。format 可选 json/text/base64；相对路径属于当前插件，当前插件目录内的绝对路径解析为同一文件身份。内置与第三方共用现有 files.* 事务、版本、CAS 和文件读取处理器。

可用 `recentFiles({… , includeDisplay:true})` 随路径和时间读取当前版本身份，以及已有的标题与图标。插件从其原始文件得到展示数据后，用 `cacheFileDisplays` 每批补齐最多五条。内核核对当前自有文件的版本和内容摘要。本机 SQL 索引用于摘要展示，可按需重建，文件正文和同步以原事务为准。已有目标 ID 的摘要列表可调用 `fileSummaries` 批量查询最多五个当前自有文件。按受管逻辑路径读取可用 `lookupFile(path,{logicalOnly:true})`。文件分页可通过 `newestUpdated:true` 按当前版本时间倒序。 `fileReferenceSummaries` 以同一插件的 `<pathPrefix>/<fileId>.json` 受管文件作为引用，每页最多返回五个仍可读的目标，支持按引用版本、目标创建或目标更新时间切换排序。续页归属原顺序与快照。

scope 默认为 shared。`scope:'device'` 写入 files/<pluginKey>/.local，不生成同步业务事务。外部绝对路径可指定 `scope:'external'`。在桌面端的插件详情中选择导入来源或导出目标。导入来源只读。导出目标支持读取、写入和删除。更换目录保留原用途。宿主核验安装身份、目录身份和路径范围。链接和空间私有目录受保护。断开位置不会删除文件。

SDK 保存记住读到的 revision/hash，外部变化返回 conflict/external_change。错误保留 requestId/fileId/scope；`dataWriteOutcome` 核对原结果，不自动生成新请求重试。设备/外部写入可通过 `pendingScopedData` 找回请求，`reconcileScopedData` 显式验证并完成同一受保护原请求，`cancelScopedData` 只取消尚未发布的上传；`forgetScopedData` 仅移除已知终态回执，Unknown 或未完成输入仍由平台拒绝清理。已准备但未确认的输入不能当缓存清掉。当前单文件有界上限为 1 MiB，大于单帧的数据走现有分块上传。自有文件上传状态返回插件内的相对 path，便于核对受保护原输入属于哪个实体，不返回私有 Root。

通用记录使用 `createRecord/updateRecord/deleteRecord/restoreRecord/getRecord/listRecords`。`typeKey` 是插件自己的集合名，由小写字母、数字及分隔符 `.`、`_`、`-` 组成，以字母开头且最多 126 字符。平台按安装身份确定插件归属。`values` 接受 JSON 字段，记录的 `entityId`、`revision`、`createdAt`、`updatedAt` 与 `deletedAt` 由平台提供。更新默认合并顶层字段，`replace: true` 整份替换业务字段，可移除旧字段。合并后的通用记录最多 12 KiB。单次写入含命令头和读取依据最多 7168 字节。更新、删除和恢复使用原实体与 CAS，`recordWriteOutcome` 核对原请求。

### 同步依赖键

`manifest/data.json` 可声明 `syncDependencies`。每个插件最多声明 64 项。`type` 只能引用本插件的 `storage.types`。`operation` 取 `upsert`、`delete` 或 `restore`。`fields` 最多含 8 个不同的标量字段。空数组表示集合版本。可用 `idKey` 匹配子实体对本实体的引用。同名依赖的字段类型和顺序必须一致。`write` 为 `true` 时更新依赖版本。为 `false` 时只读取版本。

```json
{
  "syncDependencies": [
    {"name":"group","type":"entry","operation":"upsert","fields":["groupId"],"write":false},
    {"name":"group","type":"group","operation":"delete","fields":["groupId"],"write":true}
  ]
}
```

### 托管集合

`manifest/data.json` 可声明最多 8 个 `collections`。每个集合提供 `key`、`apiContractKey`、`operations` 和 `fields`。可选 `operationPrefix` 默认为 `key`。可选字段还有 `transports`、`description`、`environments` 和 `safety`。

```json
{
  "collections": [{
    "key": "bookmarks",
    "apiContractKey": "bookmarks",
    "transports": ["http", "cli", "mcp"],
    "operations": ["list", "get", "create", "update", "delete", "restore"],
    "fields": {
      "type": "object",
      "properties": {
        "title": {"type": "string", "minLength": 1, "maxLength": 200},
        "status": {"type": "string", "enum": ["unread", "done"]}
      },
      "required": ["title"],
      "additionalProperties": false
    }
  }]
}
```

宿主为每个动作注册 `<prefix>-<action>`。写动作共享 `<prefix>-outcome`。删除默认为高影响。其他写入默认为常规。`safety` 可按已声明的写动作指定档位。传输声明可省略。选择传输仍须通过插件接口授权。View 的操作和菜单可引用合成名称。

纯托管插件使用 `runtime: "none"` 和 `entry: null`。Go 内核直接执行。插件可提供静态 Web View。需要自定义操作时使用 `runtime: "ecmascript"`。两类操作共用同一 Broker。合成操作可从 View、OpenAPI、HTTP、CLI、MCP 与 AI 助理发现和调用。发现范围由安装、授权、传输和环境共同决定。

`create` 传入 `requestId`、`entityId` 和 `values`。`update`、`delete` 和 `restore` 额外核对 `expectedRevision`。`update` 校验补丁与合并后的记录。设置 `replace: true` 时提交整份业务字段。平台校验集合的直接 SDK 写入和批量写入。`*-outcome` 只核对该集合的原请求。安装更新可新增可选字段、动作和枚举值。删除动作、增加必填字段和收窄已公开范围会被拒绝。

### 操作参数 Schema

操作输入和输出使用有界 JSON Schema 子集。闭合对象声明 `properties`、`required` 与 `additionalProperties: false`。`enum` 最多 32 个不同标量。数值用 `minimum` 和 `maximum`。字符串用 `minLength` 和 `maxLength`，按 Unicode 码点计数。

`oneOf` 恰好匹配一个分支。独立节点声明 2–8 个 Schema。对象可在基础校验后应用条件 `oneOf`。条件分支只列已声明字段的 `properties` 与 `required`，可进一步收紧对应字段。Broker 在进入业务处理器前校验输入。可判定的约束及字段会进入助理的参数错误反馈。

### 集合 SDK 与冲突恢复

QuickJS 从根入口导入 `openCollection(typeKey)`。独立 View 调用 `connectView().openCollection(typeKey)`。`list`、`get` 和 `remember` 记录已读修订。`create` 分配实体 ID。写入分配原请求 ID。更新、删除和恢复使用已读修订或显式 `expectedRevision`。写入返回修订回执。需要正文时调用 `get`。

冲突使该修订失效。界面可请用户重读后再提交。Unknown 阻止同一实体的后续读取和写入。`localPending()` 返回此 SDK 会话中的阻塞项。`pending()` 返回持久化原请求 ID。`outcome(requestId)` 核对原请求。确认或拒绝回执解除阻塞。空回执继续保留 Unknown。`forget(requestId)` 在平台报告原请求不存在时再次核对。仅空回执且实体无在途写入时，SDK 解除此类阻塞。

View 的 `openConflictResolver` 接收自有 `fileId` 或相对 `path`。传入 `typeKey` 与 `entityId` 时，View 提示重读记录并保留草稿。宿主通过 View 身份限定作用域。同步冲突使用原版本选择和回执。CAS 冲突可选择重新加载。弹窗沿用宿主浮层栈。调用方保留编辑输入。

`isConflictError` 和 `isUnknownOutcomeError` 识别写入状态。`recoverWriteFailure(error, handlers)` 在 Unknown 时调用 `checkOutcome(requestId)`。冲突时可打开宿主弹窗。用户选择恢复或重载后，调用 `reload`。调用方决定如何处理草稿。SDK 核对过程不会重复提交原写入。

插件可在 `entitySources` 中用 `binding: {kind: "records", typeKey: "contact"}` 发布自己的通用记录集合。引用沿用记录 UUID，平台只暴露已声明用途所需的身份、版本和状态。显示标题等业务信息由来源插件的 `describeOperation` 提供。

所有记录共享稀疏行存、目录和事务。宿主从安装身份确定归属。插件清单可声明 `"requiredFeatures": ["sparse-records@1"]`。宿主拒绝重复或未知的必需能力。插件无需指定记录后端。受管文件接口继续处理文档和文件。

### 字段演进和编辑

声明式集合可增加可空字段。移除可空字段会隐藏该字段。通用集合在 `manifest/data.json` 中声明 `"retiredFields": {"paper": ["oldVenue"]}`。读取结果和读取依据会隐藏该字段。插件不能用它筛选、排序或写入。整份替换仍保留隐藏值。恢复相同字段名可重新读取原值。禁止复用旧标识表达新的含义。

`updateRecord` 校验整行修订。`readRecordBasis(typeKey, entityId)` 同时返回记录和字段读取依据。调用方只提交本次操作依赖的字段。所有写入字段都须提供依据。缺少依据时宿主拒绝写入。依据已过期时保留原输入，重读后由用户决定。

```js
const basis = await readRecordBasis('paper', entityId)
if (basis) {
  await patchRecord('paper', entityId, {
    requestId,
    readHeads: {title: basis.readHeads.title},
    values: {title}
  })
}
```

### 受管附件

`writeAttachmentChunk` 写入自有附件。每帧重复相同的请求标识、名称、媒体类型和清单。清单包含附件、版本、对象三个独立 UUID、字节数、小写 SHA-256 和 `layout: 'whole'`。整件上限为 64 MiB。每帧 `contentBase64` 解码后最多 8192 字节。首次写入使用 `expectedRevision: 0`。替换时还要指定前一版本的 `predecessor` 和当前修订。

不传内容时可取得已接收字节数。按返回的 `received` 设置下一帧的 `offset`。空对象使用空字符串提交。只有 `complete: true` 才返回写入回执。最终回执丢失时先用 `recordWriteOutcome` 核对。宿主保留集合名 `reeflat-attachments`。插件使用 `readAttachmentChunk({attachmentId, versionId, offset})` 读取自有附件。按解码后的长度推进偏移。读到 `totalBytes` 时停止。

`commitRecords` 支持同一插件跨集合批量写入，最多 32 个不同 UUID。通用记录可创建、更新、删除、恢复，或通过 `check` 校验版本。普通更新合并字段，`replace: true` 替换整份字段。同一批可混合声明式集合和通用集合。字段补丁单独提交。所有版本校验、记录更新和总回执一起落盘，任意一条失败时整批回滚。中断后可查询 `recordWriteOutcome`，也可用同一 `requestId` 和原参数重试。已有回执时返回原结果，改变原参数会报告冲突。中枢按已提交的实体与原子单元接收增量。

`listRecords` 的 `filters` 为 AND，`anyFilters` 为最多 8 组非空 AND 条件的 OR，并与 `filters` 合取。两者合计最多 32 条。通用记录可以筛选顶层标量字段，缺失字段按空值处理。`contains` 对文本做 ASCII 大小写不敏感的字面匹配。`orderBy` 默认按创建时间，空值排在末尾，实体 ID 保证同值排序稳定。游标绑定筛选条件、排序方向、数据版本和授权上下文。授权始终先于计数、排序及分页。

`systemStatus()` 返回当前平台、架构、工作空间就绪状态、存储引擎与 UTC 时间；不把私有 Root 或系统执行器交给插件。

`openFile(fileId,{revision,name})` 经 `system.files.open` 打开插件自有文件的指定版本。宿主须支持 system.files.open。平台核验版本、摘要和文件身份。系统默认应用打开只读副本。此缓存不同步。常见文档、媒体和归档支持直接打开。其他类型使用另存为。笔记和任务的 `asset-open` 支持无界面调用。调用方提供所属组件、文件修订和原请求 ID。用 `asset-open-outcome` 核对原请求。

### 目录、桌面与启动目标

目录统一使用 getResourceBinding/selectResourceDirectory/listResourceDirectory/resourceEntryIcon/openResourceEntry/showResourceContextMenu。平台保留绝对路径与目录身份，插件只使用相对 entryKey；setResourceOptions 通过 binding.state 做 CAS，可隐藏 .lnk/.url 或只列可启动文件，不改动外部文件。目录按层分页，图标独立读取；系统图标支持16/24/32/48/64/96/128/192/256物理像素，PNG不超过8KiB，复杂图标按更小系统尺寸返回，保留原16KiB调用帧门禁；当前每层最多 4096 项、单页最多 20 项，目录链接/重解析点拒绝。

listDesktopItems/desktopIcon/openDesktopItem/showDesktopContextMenu 使用 Windows Shell 桌面命名空间。selectPrograms 使用原生多选窗口授权程序。平台向插件返回稳定 targetId 与名称。目录选择、程序选择和交互菜单使用当前可写 View。宿主按设备、安装、面板和槽位绑定目录。软件更新保留绑定。卸载或断开后须重新选择。

websiteIcon 需要 system.links.icon，由平台读取网站原点首页和图标，无 cookies/凭据，不访问内网或任意用户 URL 路径；有界重定向、体积、帧数和像素验证后返回小 PNG；可选网络读取最多 750ms，慢站点回退默认图标，不占满插件执行预算。normalizeIcon 是同一位图归一化器的纯输入接口；不赋予文件或系统访问权。网站打开继续使用 openLink 和系统默认浏览器。

`platform.workspaces.panels` 接受 `pluginKey` 和 `operation`。它返回当前环境中该接口可用的面板引用。将 `items` 中的引用原样传给目标接口的 `panel`。用 `nextOffset` 作为 `offset` 继续读取。内置助理和外部 Agent 均需按项授权该平台操作。目录操作还需已有的目录授权。

getViewState/setViewState 保存组件的设备级偏好。平台核验当前安装、组件身份与 CAS state。目录读取、图标、选项和偏好接口可传 `panel:{workspaceId,panelId,viewKey}`。`files/open` 提供同一 `panel`、`browse` 返回的 `state`、相对 `id` 和 `requestId`。用 `files/open-outcome` 核对回执。`files/disconnect` 按组件和状态解除授权。Windows 上的 `launcher/launch` 使用所属组件和原目标。快捷方式校验修订，目录目标校验授权状态。用 `launcher/launch-outcome` 核对回执。

Windows 原生 Shell 菜单要求当前宿主支持对应菜单操作，实际命令执行前继续核验当前授权和执行认领；保留系统扩展，有本地命令时在“更多”合入平台工作台操作，没有时直接显示工作台操作；主进程验证所属窗口并在原调用交付后路由。组件不自行实现菜单窗口或系统执行器。打开/取消菜单不产生系统执行记录；仅在原生命令认领时持久化回执，实际执行后的 Unknown 仍需核对，不自动重放。历史未观察回执阻止新的命令时返回可恢复的 system_action_pending，不将当前未执行请求视为 Unknown 或停用插件。

### 本机外部应用与 Agent

「设置 → 网络服务」按空间控制本机接口与远程接口。两项默认关闭。Windows 中枢和接口共用服务端口。新空间默认使用 53880。已有空间优先沿用已经发布的中枢端口，其次沿用原接口端口。多个空间同时监听时，各自指定空闲端口。

本机应用通过 127.0.0.1 使用空间令牌。Windows DPAPI 保护令牌。本机界面提供复制和更换入口。远程接口使用外部 Agent 限时凭据。打开远程访问后，设置显示局域网 HTTPS 地址。同机 HTTPS 隧道也可将 `/api` 和 `/mcp` 转给本机回环地址。隧道保留域名作为 Host。

接口随软件运行，Windows 关闭所属空间窗口就停止内核和监听；最小化到托盘仍在运行。--api-only 已停用。软件保持打开时，插件声明与服务不依赖组件是否挂载，调用不需要切换到该工作台。无需创建第二空间或第二个写入内核。需要用户选择/确认的原生交互仍不能代替用户授权。

「设置 → 插件接口」提供设备总开关、逐插件开关和逐接口开关。插件选择绑定安装 UUID。更新保留选择，新安装默认开放。开关同时控制内置助理和声明的外部 HTTP/MCP 接口。常规插件依赖按 `apiDependencies` 执行。工作台的软件操作在「AI 助理」单独授权。设置通过 `platform.plugins.api-access.read`、`operations` 和 `configure` 读取并保存。变更校验目录上下文、安装身份、修订和 CAS state。撤权中已提交但无法核对的写入返回 Unknown。Root 管理令牌代表所属空间的可信用户。

可信用户接口使用 `Authorization: Bearer <token>`。

- `GET /api/operations`：当前允许通过 HTTP 调用的实际操作、读写效果和已声明 Schema。
- `GET /api/catalog?transport=mcp`：平台类别与当前插件的概览；增加 plugin=platform 或 plugin=<key> 查看该层方法。transport 也可为 http，缺省为 http。
- `POST /api/operations/<URL 编码的 operationId>`：请求体直接是该方法的 input，返回 Broker 回执。
- `POST /api/broker`：请求 {format:1,id,operationId,input}，复用同一调用与传输检查。
- `GET /api/openapi.json`：从当前目录生成 OpenAPI 3.1.1，按平台类别和插件分类，每个方法对应实际可调用的 POST 路径。已有插件使用其声明的输入输出 Schema；未声明参数的旧有平台方法展示未知结构，不能将其解释为无参数，实际处理器继续执行全部校验。
- `GET /api/docs`：自托管 Swagger UI 的认证入口，可从设置打开；静态页面/资源不包含空间数据。输入令牌后才读取规范，令牌只保存在当前页面内存，不写本地存储或请求 URL。可展开方法、查看参数并显式执行请求，不依赖 CDN。
- `POST /mcp`：标准 Streamable HTTP MCP，统一入口提供 reeflat_catalog、reeflat_call、reeflat_observe。先查看概览，再以 pluginKey=platform 或插件 key 查看对应的 API、方法、Schema 和读写效果，最后传 operationId/input 调用。
- `POST /mcp/plugins/<key>`：特定插件的 MCP 入口，每个已声明的方法直接注册为独立工具，输入使用其真实 Schema。无公开 MCP 方法的插件不产生工具入口。
- `POST /api/observed` 的 {delivery} 或 reeflat_observe：只确认客户端实际观察到的 systemDelivery；未观察到的系统副作用不能报完成。

MCP 客户端使用上述 URL 和 Authorization 请求头，不需要 stdio 命令或打开工作台。当前为无状态请求/响应，不提供持续流订阅。HTTP 200 或 MCP 传输成功不代表业务成功，必须检查 ok/code；Unknown 保留原请求并查询原回执，不自动重发写入。

platform.storage.describe 返回空间身份、存储和同步范围；platform.storage.discover 输入 {pluginKey} 发现当前安装的 files/data/config 方法；platform.storage.invoke 的 {pluginKey,operationId,input} 限定在该安装的自有范围内。业务请求 ID 使用插件声明的 allocate 方法分配；SDK 的 newId 内部复用 identity.allocate 生成标准 UUIDv7，system.status 读取本机状态。外部调用权不把平台 SQL、私有目录或授权签发器交给插件。

匿名业务请求、错误/跨空间令牌、错误 Host、其他网页 Origin、令牌管理和目录授权签发操作均拒绝。仅接口自身的同源文档页可使用 Origin。更换令牌使旧令牌失效；发现与调用都重新核对当前注册和声明，停用/卸载即失效。本机验证不替代远程账号/同步 HTTP 的门禁。

### 外部 Agent 会话

内置助理的便捷工具会补齐插件参数。外部调用按插件目录中的 Schema 传参。灵感胶囊的纯文本 `capture` 传入 `sourceUrl: ""` 和 `assetIds: []`。

在「网络服务 → 外部 Agent」生成凭据。选择请求批准、替我批准或完全访问。凭据只显示一次，有效期 24 小时。撤销后，凭据立即失效。已提交动作保留回执。

请求批准和替我批准模式的待审批写入使用 MCP 表单。Reeflat 将操作预览发给支持表单的客户端。用户在原对话确认或拒绝。HTTP 和不支持表单的客户端返回 `agent_approval_unavailable`。Reeflat 复用内置助理的审批处理器。批准绑定原请求。执行前核对权限和版本。

- HTTP 使用 `POST /api`。MCP 使用 `POST /mcp` 的 `reeflat_agent` 工具。两端使用同一 Agent Bearer 凭据。已有连接可继续使用 `/api/agent` 和 `/mcp/agent`。
- `{action:"catalog"}` 列出已获授权的插件与平台。加入 `pluginKey` 查看操作与 Schema。用 `nextOffset` 继续分页。平台的 `pluginKey` 为 `reeflat/platform`。
- `{action:"invoke",pluginKey,operation,input,requestId}` 调用已发现的操作。业务写入需要外层 UUIDv7 `requestId`。查询和分块传输按操作 Schema 传参。分块传输沿用输入里的原上传 ID。最终提交应用会话批准。
- 写入返回计划和动作回执。`{action:"status",requestId}` 查询原计划。`{action:"check",requestId}` 核对 Unknown。审批连接中断后，沿用原 MCP 请求参数和 ID 再次显示审批。已执行请求返回原回执。改参数返回冲突。
- `platform.backup.list` 列出 ZIP。`platform.backup.create` 在当前空间生成备份。`platform.backup.restore` 接受 `backupName`。恢复副本写在当前空间的同级目录。两项复用平台备份处理器。

| 界面动作 | API |
| --- | --- |
| 读取日记、恢复条目和附件 | `journal/entries`、`entry`、`asset-*`、`save-entry`、`entry-outcome`、`restore-entry` |
| 胶囊归档并创建或追加笔记 | `capsules/archive`、`archive-outcome`、`review-reconcile` |
| 保存长笔记或任务正文 | `notes/source-*`、`tasks/body-*` |
| 调整工作区、组件与偏好 | `platform.workspaces.read`、`change`、`select`、`preferences`、`layout.*` |
| 管理扩展、通知与现有同步连接 | `platform.plugins.*`、`platform.notifications.*`、`platform.sync.*.auto.*` 的已授权方法 |

### 声明公开方法

operations 定义处理器 key、domainOperationKey、inputSchema 和 outputSchema，可附 description（字符串，最多 4096 字节）。单插件声明、API 方法列表、View 允许方法和 Broker 单批注册统一最多 128 项，超限拒绝。providedApis 指定 apiContractKey、operations 和 transports；只有明确包含 http 或 mcp 的方法才进入相应外部目录。API 依赖通过 apiDependencies 声明 provider、apiContractKey 和 read/write 效果，SDK 使用 discoverApi/invokeApi 调用公开接口。接口 ID 不能绕过依赖声明。调用方不能直接读写提供方的原始数据。

每个插件可同时公开最多八个 API 契约，每个操作只归属一个契约。增添不兼容的新接口时，保留原契约和操作，使用新契约和操作 key 发布新版。插件安装、内置更新和同步接收共用公开契约校验，保留操作效果、传输以及入参和返回值兼容性。允许扩宽可接受的输入、收紧输出和增加操作。已发布的 View key、View 种类、设置 key 与设置类型继续可用。更新须保留插件、既有 View 和公开 API 的有效运行环境，也可以扩大适用范围。新增 View 和操作可声明自己的环境限制。显示名称可改，新增设置使用缺省值。需要改变数据类型时使用新的设置键。

公开写操作可添加 `agent` 声明。`safety` 为 `routine` 或 `high-impact`。`outcome` 指定同一插件的公开回执操作。原操作与回执共用 `requestId`。回执额外字段来自原参数。`allocate` 声明预分配 UUIDv7 的字段。`preserveRequestId` 保留已有上传的请求 ID。内置接口可用 `useResult` 记录处理器结果。缺少确认结果时保留 Unknown。`staging` 标记准备或核对原传输的方法。Broker 将暂存和传输恢复归类为写入。第三方写入按高影响处理。

内置助理用 `plugin_catalog_describe` 盘点操作。盘点返回操作名、读写权限和安全标记。指定 `operation` 查询一个操作的参数和描述。

内置 Notes、Tasks、Launcher、Files 也从各自的有效声明注册。新增功能在所属插件的 `manifest/api.json` 声明方法与传输，由统一 Broker 公开。纯界面插件可没有数据 API；当前 Welcome 没有声明公共数据方法，不伪造空工具。通用文件管理仍由平台受限存储 SDK 提供。

设计参考 [SiYuan 插件样例](https://github.com/siyuan-note/plugin-sample) 的 saveData/loadData 与内核文件接口、[Obsidian Vault API](https://docs.obsidian.md/Plugins/Vault) 的宿主统一管理。实现复用仓库现有 SQLite、Broker、SDK、Windows 文件能力和 Node HTTP，不另加存储框架。

## 包的跨设备同步

用户插件和主题通过受管块共享包内容与安装、启停选择。受信空间自动采纳合法选择。未信任空间只接收并标记待信任。安全模式暂停采纳。宿主版本不足时，插件暂停运行和文件投影。主题回退默认，保留共享选择。升级后自动恢复。旧格式和损坏包需重新安装标准 `package.zip`。共享安装选择与设备执行绑定分离，已有安装 ID 保留，新设备获得自己的绑定；原生目录/程序授权和密钥不会复制。

platform.plugins.sync-status 只读返回 pendingRequests 与 issues；保留原文件请求，绝不代替调用方重发。收到已启用扩展的不兼容更新时，已有可运行版本继续服务，状态记录该更新。停用、卸载、损坏和权限校验仍按原有准入处理。内置模块随软件交付，用户包不能覆盖。插件普通文件默认 Shared，显式 device 文件、原输入/草稿、设备参数和私有授权继续按原边界保留。完整范围见 [数据](DATA.md) 和 [同步](SYNCHRONIZATION.md)。

## UI 与后台

可信内置 View 可直接挂载。第三方静态 View 使用受控租约、资源映射、来源和隔离执行；不取得 Node/fs/child_process 或宿主内部对象。Docker 浏览器复用同一 View SDK、平台菜单、通知、参数弹窗与主题快照；声明的 HTML/ESM/CSS/图片在 opaque sandbox 内加载，本地模块使用 es-module-lexer 解析。网络、父页面存储、窗口导航和任意资源读取被阻断；只允许声明包内的资源和受控桥调用。动态 import 必须是包内字面路径，不支持任意外链或运行时拼接模块。

浏览器消息仍为 16 KiB，主题仍为 12 KiB；包分发资源清单不塞进 SDK 状态。选中的共享图标经原资源 API 和有界桥帧读取，宿主令牌不进入 iframe。主题切换沿用原组件和未提交输入；旧客户端租约超时只释放会话，不删除组件或业务。浏览器和移动端须明确拒绝没有的平台能力。

工作台组件外壳由宿主提供可选标题栏与内容区，插件通过声明注册 View 和菜单贡献，不自行添加宿主关闭、拖动或缩放控件。标题显示由现有工作台偏好控制；移除组件只在“编辑工作台界面”中提供，保留插件数据。编辑期间宿主遮罩并阻断内容交互、隐藏原生视图，保留原实例和输入；布局继续使用原公开工作台 API、稳定 Panel UUID 与 layoutState/CAS，不建立第二套布局数据。

`recentFiles` 按所属插件、目录和扩展名返回最多五条已发布文件元数据，按提交的更新时间排序。组件可从路径获得已发布标题，读详情走原有文档操作。

后台服务与 View 生命周期分离，声明后按需激活。正常业务拒绝、写入结果未知、原生资源暂不可用和调度拥塞不销毁健康脚本实例，不撤销插件准入或连带停止依赖插件。取消、更新、撤权、卸载和真实脚本执行故障按所属范围停止贡献、调用和订阅，业务数据及界面输入保留；软件关闭后释放所属运行时。有界执行、内存、并发和消息预算不能因“官方插件”省略。

### 变更订阅与提醒

提供者在 providedApis 中公开只读方法；消费者声明 apiDependencies 后使用 watchApi，回调只读且重新核验安装、授权和结果版本。任务 schedule 提供紧凑时间/状态投影。纯服务可用既有 intervals 激活一次后台订阅，无需打开 View；业务提交、Shared Apply、回收与撤权沿用同一失效路径，不发送未提交的成功事件。

业务保存回执确认本机提交。远端实体事件在投影可读后分发。`subscribeEntityChanges` 由可信宿主传递受影响的域和实体。View 的 `contentRevision` 仍用于读取提示。业务读取继续核对权限和版本。

编辑器保持挂载。IME 组合和未决写入完成后再处理远端更新。`mergeFields` 合并独立字段。`planTextMerge` 提供正文重叠区。`resolveTextMerge` 应用明确的本端、远端或两端选择。文件未知结果按原请求核对。导入、停用和卸载仍服从授权和恢复边界。

可信 Root 宿主及外部用户通过 platform.events.subscribe/next/close 订阅目录标注 watchable 的公开读操作；HTTP POST /api/events 适配同一调用为 SSE。MCP 通过目录内的相同方法等待变化，当前没有协议原生 subscriptions/listen。只合并当前快照，断线重订阅；句柄有界、绑定安装与传输且不跨进程持久化。@reeflat/plugin/subscriptions 的 watchOperation 接受已授权的 Root-owner invoke，不能向隔离插件注入宿主调用权；插件仍使用现有 watchApi/subscribeEvent。

插件通过 `notificationSources` 登记提醒。Host 在 View 外对账和调度。计划可以声明 `target: {sourceKey, entityId}`，目标须由提供者当前声明和拥有。日历只为自有日程登记。`notifications.status` 读取安装级策略和本地投递状态。`notificationConflicts` 按调用者的来源权限查询同分钟排期，用于编辑提示。保护表单的日期字段可以声明 `reminder`，由宿主展示当前输入的重叠项。

Root Broker 提供 `platform.notifications.settings`、`list`、`conflicts` 和 `dismiss`。`dismiss` 用 `state` 做 CAS。`list` 按权限查询 `pending`、`upcoming` 和 `history`。可信宿主通过 `platform.notifications.open` 复核当前账号、安装和目标再定位。安装级策略写入走可信宿主。单 Root 凭据的 `configure` 请求返回 `forbidden`。`nativeSupported` 表示原生渠道能力。`unknown` 记录不重发。

Windows 关空间窗口停止该 Root 的订阅、调度、接口及原生通知，最小化到托盘仍是软件运行；Docker 服务随容器应用停止，关闭浏览器仅释放该客户端订阅。移动端的阻塞式桥拒绝长等待，实机通知另行验收。

### 通用弹窗与通知

`@reeflat/plugin/ui` 提供框架无关的 `openDialog/registerLayer/bindPopover/confirm/notify`，统一层级、外部/Esc关闭、焦点与定位，样式继续按需引入 `@reeflat/plugin/ui.css`。每个 Document 共用一套栈；不自动增加标题栏或关闭按钮。模块持有内容与输入，异步关闭保护失败时保留内容。通知独立于弹窗栈，显示位置、定时、更新和去重由同一管理器处理。

独立 View 可通过 `connectView().notifications.show(message, {key,tone,duration})` 在所属工作台显示通知，返回的句柄支持 `update/close`。请求不接受调用方传入 surface 身份；宿主绑定当前 View、校验消息与预算，退出时清理该 View 的通知。

SDK 根入口原有的 `openDialog(prompt,resultOperation,context,completionOperation?)` 继续负责受保护的工作台级表单/编辑器/确认，与 DOM UI 模块的同名函数用途不同。Windows 由所属工作台的容器承载，保持请求身份、CAS、草稿、提交、ack 与 Unknown。关闭上层表单不会同时关闭设置，也不把取消输入当作已提交数据。精确参数和示例见 [通用界面与浮层 SDK](sdk/UI.md)。

## 两类扩展

设置中只有插件和主题两个分类。插件页仅管理启停、配置、安装/更新和卸载，不提供打开业务页面的按钮。工作台统一添加组件。

两类扩展共用现有包校验、安装身份、版本、撤销和资源读取机制，不另建注册库。`platform.plugins.list` 可按 `kind:plugin|theme` 在分页前筛选，返回每项 kind；bundled 表示受信 Host 记录的随软件内置来源，用于管理展示，独立于当前设备的 available 和运行视图的 trustedBuiltin，不授予执行能力或卸载权限；游标绑定分类、Host 和目录版本。inspect/install 接受同一 kind，内容与分类不符时拒绝；同一安装 key 更新不能改变分类。缺省 kind 可读取完整扩展目录。


主题提供 CSS 或语义图标，也可同时提供两者，支持安装、卸载、热切换。作者可用 SCSS，但宿主只消费构建后的 CSS。公开稳定 data-part/语义变量/扩展槽；主题不执行业务脚本。

默认 CSS 变量包含基础色板、明暗输入和语义/组件三层。可信内置组件共用宿主变量；独立 Web View 按需通过 browser SDK 的 `applyTheme` 应用当前语义/组件快照与 `color-scheme`，不强制采用宿主布局。业务弹窗也跟随当前快照实时更新。快照最多 512 项、12 KiB，单名 64 字符、单值 512 UTF-8 字节；原 16 KiB View 帧上限保持。模式输入与基础色板不跨 View 分发，超限拒绝而不截断。变量目录见 [主题变量](sdk/TOKENS.md)。

主题通过受控资源映射提供图标。共享偏好 `preferences.globalThemeKey` 保存唯一选择。先确认主题可以启用，再保存选择。停用或卸载当前主题前先切回默认。损坏时保留选择，并允许直接停用或卸载。具体见 [主题 SDK](sdk/THEME.md)。

可选 CSS 导出 `@reeflat/plugin/ui.css` 与宿主共用标准控件和组合样式，第三方仍自选框架与布局；配合 `applyTheme` 使用当前变量，不注入样式或赋予系统能力。原生 HTML 保留浏览器交互，复杂 ARIA 组件行为由调用方实现。精确标记和用例见 [通用界面样式](sdk/UI.md)。

当前仅提供本地包安装。市场校验不联网。

受管文件 SDK 的 listFileConflicts、listFileConflictVersions、readFileConflict、resolveFileConflict 和 fileConflictOutcome 仅作用于调用插件所属文件和通用记录。列表与版本分页，正文按原有分块预算读取；共同基线与保留分支不是当前可写正文。选择版本使用精确冲突指纹、原 requestId 和回执，HTTP/MCP 由插件自己的 operations/providedApis 声明复用同一处理器。FileWriteOutcome 的 committed 可带 conflicted:true，调用方须进入合并，不能将已提交分支误报为未知或自动重发。

## 验收

冻结宿主后，从仓库外独立构建至少两个此前未知插件，使用至少两种前端构建方式，覆盖一个无 UI 服务。安装、授权、运行、更新、禁用、卸载、重装及冷开闭环中宿主核心字节不变，数据和身份保留。

按声明的宿主环境安装并运行示例。检查空间信任、更新、卸载和数据保留。参照[独立插件示例](examples/PLUGINS.md)。

平台图标从本地 [Reeflat 线性图标](themes/ICONS.md) 产生，稳定名称使用 `reeflat-` 前缀。框架无关 SDK 的 `createIcon` / `setIcon` / `listIcons` 与 React 的 `Icon` 共用同一注册状态；平台、内置组件、编辑器及连接的独立视图均使用该入口。`platform.plugins.resources.read` 可按受控目标提供 `path` 或 `icon` 二选一；后者仅解析当前有效安装的 appearance.icons 资源，不返回私有路径。图标随主题选择。IPC 只传映射元数据。更新时保留内容与挂载。

受管文件的 `listFiles({pathPrefix})` 可按自有相对目录的路径索引分页。指定目录时按逻辑路径排序，返回的游标绑定目录和列表版本。日记用该查询读取日期索引，无需改变现有数据空间格式。

### 日历来源

插件可在清单声明 `calendarSource`，值为同时列在 `operations` 与 `providedApis` 中的读取操作。该操作接收 `CalendarRange`，返回 `CalendarPage`。 `from` 和 `until` 是本地视图边界换算后的 UTC 时间，`fromDay` 和 `untilDay` 是同一范围的自然日边界。开始包含、结束排除。日期项用 `YYYY-MM-DD`，时刻用含时区的 ISO 时间戳；跨期事项与查询相交即返回。每个事项提供在该来源内稳定的 `id`、`title` 和 `start`，可选 `end` 和简短 `label`。 `summary=true` 时可用简短标题并省略明细。分页只返回有界页，`nextCursor=null` 表示读取完成。

消费者通过 `listCalendarSources` 发现本地已启用的来源，用 `readCalendarSource` 走同一 Broker 的已声明读取操作。平台检查来源身份和运行环境。持久提交驱动视图刷新，事项正文和写入由所属插件管理。
