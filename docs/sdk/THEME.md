# Reeflat 主题与图标 SDK

主题的交付核心是CSS和本地资源。作者可使用CSS或SCSS，用户只安装最终CSS产物，不需要编译工具。

## 契约

内置和第三方外观都使用 `plugin.json`。清单文法固定为 `format: 1`。请显式声明 `minAppVersion`，例如 `"0.0.4"`。请省略 `sdk` 和 `dataSchemaVersion`。填 `null` 也会导致拒绝。主题和图标须分别打包。版本规则见[插件 SDK](../PLUGIN_SDK.md#作者声明文件)。

宿主会拦截缺失或非法的最低版本。软件版本过低时也会拦截。管理页保留安装记录。宿主回退到默认主题或默认图标。默认资源的清单分别位于 [kestrel-web](../../themes/kestrel-web/plugin.json) 和 [reeflat-icons](../../themes/reeflat-icons/plugin.json)。

默认主题位于 themes/kestrel-web/；主题、图标包的实际清单及资源字段以当前声明、sdk/theme/index.d.ts、pack.mjs和宿主消费者为准。受控包使用统一安装身份和资源校验，不创建另一套注册库。

主题可以控制宿主颜色、字体、间距、圆角、线条、阴影、布局与动效；公共变量和稳定部件是默认适配入口，不限制普通Web CSS的表达能力。插件仍负责自身布局，按需消费主题变量。

主题不能执行业务脚本、访问数据、取得系统权限或改变身份。资源路径、MIME、大小、来源与卸载生命周期经Host验证，不允许任意网络或本机文件逃逸。

## 编写与封包

使用 `node sdk/theme/pack.mjs init <目录>` 创建 CSS 主题，末尾加 `icons` 创建图标包。编辑生成的 plugin.json 和静态资源，再执行 `node sdk/theme/pack.mjs build <目录> <输出.reeftheme>` 或 `<输出.reeficon>`。输出必须位于源码目录外；安装分别进入「设置 → 主题」或「设置 → 图标」。

使用当前统一 envelope（manifest + files）；静态声明 runtime 为 static，顶层 entry/defaultViewKey 为 null，无业务操作、权限、View、后台及 storage。appearance.resources 列出全部资源；CSS 主题指定 appearance.entry 且 icons 为空，图标包 entry 为 null 且 icons 映射语义名到图片。每个资源有大小和 SHA-256，Host 再次验证；封包器不输出旧的 theme.json/tokens 归档格式。

平台语义名以 `reeflat-` 开头，如 `reeflat-settings`、`reeflat-add`、`reeflat-sidebar-collapse`、`reeflat-logo`；完整名称和来源见 [内置目录](../../themes/reeflat-icons/catalog.json)。图标包可以覆盖内置名称，也可以用自己的命名空间添加名称。缺少或加载失败的单项使用同名内置图标，未知名称显示帮助图形。SVG 继承当前颜色，普通图标源描边为1.25；主题变量 `--rf-icon-size`、`--rf-icon-color`、`--rf-icon-stroke-width` 控制内置渲染。第三方 SVG 由隔离的图片通道呈现并通过 alpha 遮罩着色，几何和描边由包本身决定；PNG/JPEG/WebP 保留原图颜色。静态外观包最多 256 个名称及资源，单资源 1 MiB、总包 4 MiB。主题与图标分别选择，主题包内的图片作为 CSS 资源。主题和图标资源均保存在 themes/<key>/<version>/。

## 变量使用

默认主题采用 Fernpost 的灰白/炭黑和金色基调、小圆角与轻阴影，变量集中于 [tokens.css](../../themes/kestrel-web/tokens.css)。主题直接覆盖 `:root` 中的 `--rf-*`，例如分别指定 `--rf-light-accent` / `--rf-dark-accent`，或统一调整 `--rf-button-radius`、`--rf-input-border-width`、`--rf-card-shadow`、`--rf-type-font-size`。完整分类和运行时限制见 [变量维护](TOKENS.md)。

模式由平台设置控制，主题通过两套输入适配浅色/深色。独立 Web View 按需消费 SDK 的当前变量；内置组件和业务弹窗复用同一套值。不会为了更换主题重建组件、切换数据空间或修改业务数据。主题 CSS 的资源加载和撤销继续使用统一受控通道。

## 内置资源

默认主题、品牌和图标选择各有独立入口。[品牌资源](../themes/BRAND.md) 记录平台导出方式，[内置图标包](../themes/ICONS.md) 记录稳定名称、维护工具和许可。

## 开发与验证

参考 [界面规范](../DESIGN.md)、[变量维护](TOKENS.md)及 [当前插件契约](../PLUGIN_SDK.md)。安装、热切换、卸载和冷开必须在真实宿主核对；可访问性、reduced-motion、中文/英文与插件输入保护不能省略。

资源使用已注册的字段和变量。封包后在目标宿主中检查安装、切换、卸载和恢复。
