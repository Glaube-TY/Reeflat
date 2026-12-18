# @reeflat/plugin

Reeflat 插件作者 SDK。逻辑插件从 `@reeflat/plugin` 注册声明中的操作；独立网页视图通过 `@reeflat/plugin/browser` 连接宿主。SDK 独立版本与扩展的 `minAppVersion` 无关。

```js
import { connectView, applyTheme } from '@reeflat/plugin/browser';
const view = connectView();
const unsubscribe = view.onState(state => applyTheme(state.theme));
// 卸载时调用 unsubscribe()，并撤销或释放本视图的资源。
```

在 `plugin.json` 中显式填写 `version`。可声明 `url`、`author`、`readme`、`appIcon` 和 `preview`。打包器会检查声明的展示文件。构建后运行 `reefpack <已构建的目录> package.zip`。输出须位于源目录之外。可自定义文件名，保留 `.zip` 后缀。根清单 `plugin.json` 列出每项资源的大小和 SHA-256。压缩包与展开总量各限 4 MiB。只依赖文档化导出。本包保留随附的第三方素材声明。

[作者指南](https://github.com/Glaube-TY/Reeflat/blob/main/docs/PLUGIN_SDK.md) · [界面与浮层](https://github.com/Glaube-TY/Reeflat/blob/main/docs/sdk/UI.md) · [稳定边界](https://github.com/Glaube-TY/Reeflat/blob/main/docs/sdk/STABILITY.md)。如需与当前包精确匹配，请查阅对应源码修订。
