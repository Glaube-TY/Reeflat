# SDK 稳定边界

`@reeflat/plugin` 和 `@reeflat/theme` 各自采用独立语义化版本，不跟随软件版本号。`plugin.json.version` 是扩展自己的版本；`minAppVersion` 比较宿主软件版本，不是 SDK 版本。安装 SDK 也不意味着宿主已授予能力。

| 级别 | 作者可以依赖什么 |
| --- | --- |
| stable | 下面列出的包入口及文档化类型、操作输入输出与失败语义、视图生命周期，以及明确命名的主题钩子。改变语义需要兼容处理，不能悄悄挪用旧名称。 |
| experimental | 明确标注为试验的预览接口、未纳入稳定表的提案。使用前探测，提供回退；提案本身不表示宿主已经实现。 |
| internal | 其余源码路径、实现辅助函数、未列名的部件、class、DOM 层级及内部 `data-*`、具体 RGB 和默认尺寸、序列化或展示顺序、原生按钮和系统行为。不得据此判断权限或数据状态。 |

### 包、操作和生命周期

- `@reeflat/plugin`：根入口及 `/browser`、`/ui`、`/ui.css`、`/icons`、`/icons-react`、`/sidebar-react`、`/emoji`、`/emoji-react`、`/document-icon`、`/resource-display`、`/gestures`、`/page`、`/sync`、`/subscriptions`。类型随对应导出；不要导入包内实现文件。CLI 为 `reefpack`。
- `@reeflat/theme`：根入口的主题作者类型及文档化 `init`、`pack`；CLI 为 `reeftheme`。随包的 `view-tokens.json` 是变量**名称清单**，不是额外的 JS 子路径导出，也不是主题颜色配置格式。
- [插件 SDK](../PLUGIN_SDK.md)中已文档化并由宿主注册的操作，其输入、返回和权限边界是契约；发现或安装不代表可执行。拒绝授权（`forbidden`）不可假作成功；`capability_unavailable` 表示能力不可用，不等同永久授权拒绝。`conflict` 需要重新读状态；未知写入结果不要盲目重试。不要依赖错误消息的措辞。
- 独立视图使用 `connectView()` 读取状态并用 `onState` 接收更新；按当前可见性、只读状态和有效生命周期更新 UI；离开时取消订阅并释放资源。主题经 `applyTheme` 应用和撤销；不要求重挂视图。表面、会话和挂载身份不能持久化为操作权限。

### 主题和部件白名单

独立视图的命名 Token 以 [view-tokens.json](../../sdk/theme/view-tokens.json) 为准；宿主基础色板、明暗输入、移动外壳及标题栏专用变量不因此传入视图。宿主主题可以依赖 [TOKENS.md](TOKENS.md) 明确列名的外观钩子，但不能以通配前缀推定新字段稳定。超预算时应为未提供的项设置 CSS 回退。

| 稳定 `data-rf-part` 值 | 出现场景 |
| --- | --- |
| `window-titlebar` | 提供窗口控制的桌面宿主标题栏。 |
| `window-brand` | 上述标题栏中的品牌标记。 |
| `window-controls` | 上述标题栏中的按钮组；不冻结按钮个数、动作或系统行为。 |
| `checklist-row` | Markdown 待办的预览行。 |
| `checklist-marker` | 该行的勾选标记区。 |
| `checklist-text` | 该行的正文。 |

这是穷尽的**稳定部件**表，不是宿主已使用属性的全表。比如 `titlebar-actions` 和设置页内部标记不在契约内。Android、浏览器和未启用窗口控制的表面不保证出现任何桌面 chrome；没有相应内容或处于源码模式时也不保证渲染 checklist。主题只装饰，不改变行为。
