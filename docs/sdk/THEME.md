# Reeflat 主题与图标 SDK

主题可以提供样式、语义图标或两者。请先将 SCSS 编译成 CSS。用户只需安装一个静态包。

## 契约

内置和第三方外观都使用 `plugin.json`。清单文法固定为 `format: 1`。请显式声明 `minAppVersion`，例如 `"0.0.4"`。请省略 `sdk` 和 `dataSchemaVersion`。填 `null` 也会导致拒绝。版本规则见[插件 SDK](../PLUGIN_SDK.md#作者声明文件)。

[kestrel-web](../../themes/kestrel-web/plugin.json) 是唯一内置主题。`reeflat-default` 代表默认选择。第三方主题在此基础上覆盖样式或图标。

宿主用 `preferences.globalThemeKey` 保存共享选择。一次切换只使用同一安装修订的样式与图标。选中项损坏或不可用时，两者都回退到默认值。此时宿主保留用户选择。

主题可以控制宿主颜色、字体、间距、圆角、线条、阴影、布局与动效；公共变量和稳定部件是默认适配入口，不限制普通Web CSS的表达能力。插件仍负责自身布局，按需消费主题变量。

主题不能执行业务脚本、访问数据、取得系统权限或改变身份。资源路径、MIME、大小、来源与卸载生命周期经Host验证，不允许任意网络或本机文件逃逸。

## 编写与封包

使用 `node sdk/theme/pack.mjs init <目录>` 创建 CSS 主题。请显式填写发布版本。编辑生成的 plugin.json 和静态资源，再执行 `node sdk/theme/pack.mjs build <目录> package.zip`。输出必须位于源码目录外。文件名可自定，后缀须为 `.zip`。

清单使用 `runtime: "static"`。顶层 `entry`、`defaultViewKey` 为 `null`。主题不能包含脚本、视图或数据版本。宿主根据 `appearance` 推导形态。

| 形态 | `entry` | `icons` | 应用结果 |
| --- | --- | --- | --- |
| 纯样式 | CSS 路径 | `{}` | 自定义样式和默认图标 |
| 纯图标 | `null` | 语义名到图片路径的映射 | 默认样式和自定义图标 |
| 含图标 | CSS 路径 | 语义名到图片路径的映射 | 同时应用两种覆盖 |

两项都空时拒绝打包。纯图标主题禁止 CSS 和字体。`appearance.resources` 列出全部运行资源。`files` 只收录运行资源和[展示文件](../PLUGIN_SDK.md#包展示字段)。两组路径不能重叠。封面或截图不能代替主题内容。

平台语义名以 `reeflat-` 开头，如 `reeflat-settings`、`reeflat-add`、`reeflat-sidebar-collapse`、`reeflat-logo`；完整名称和来源见 [内置目录](../../themes/kestrel-web/icons/catalog.json)。主题可以覆盖内置名称，也可以用自己的命名空间添加名称。缺少或加载失败的单项使用同名内置图标，未知名称显示帮助图形。SVG 继承当前颜色，普通图标源描边为1.25；主题变量 `--rf-icon-size`、`--rf-icon-color`、`--rf-icon-stroke-width` 控制内置渲染。第三方 SVG 由隔离的图片通道呈现并通过 alpha 遮罩着色，几何和描边由包本身决定；PNG/JPEG/WebP 保留原图颜色。静态外观包最多 256 个名称及资源，单资源 1 MiB、总包 4 MiB。主题资源保存在 `themes/<key>/<version>/`。

## 变量使用

默认主题采用 Fernpost 的灰白/炭黑和金色基调、小圆角与轻阴影，变量集中于 [tokens.css](../../themes/kestrel-web/tokens.css)。主题直接覆盖 `:root` 中的 `--rf-*`，例如分别指定 `--rf-light-accent` / `--rf-dark-accent`，或统一调整 `--rf-button-radius`、`--rf-input-border-width`、`--rf-card-shadow`、`--rf-type-font-size`。完整分类和运行时限制见 [变量维护](TOKENS.md)。

模式由平台设置控制，主题通过两套输入适配浅色/深色。独立 Web View 按需消费 SDK 的当前变量；内置组件和业务弹窗复用同一套值。不会为了更换主题重建组件、切换数据空间或修改业务数据。主题 CSS 的资源加载和撤销继续使用统一受控通道。

## 内置资源

[品牌资源](../themes/BRAND.md) 记录平台导出方式。[内置图标](../themes/ICONS.md) 记录稳定名称、维护工具和许可。

## 开发与验证

参考 [界面规范](../DESIGN.md)、[变量维护](TOKENS.md)及 [当前插件契约](../PLUGIN_SDK.md)。安装、热切换、卸载和冷开必须在真实宿主核对；可访问性、reduced-motion、中文/英文与插件输入保护不能省略。

资源使用已注册的字段和变量。封包后在目标宿主中检查安装、切换、卸载和恢复。
