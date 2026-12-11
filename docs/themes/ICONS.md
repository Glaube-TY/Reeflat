# Reeflat 线性图标包

本地内置图标包，语义名称以 `reeflat-` 开头。名称、用途和 Lucide 原始名称见 [catalog.json](../../themes/reeflat-icons/catalog.json)，安装声明见 [plugin.json](../../themes/reeflat-icons/plugin.json)。SVG 是可编辑的产品源码；运行、构建和切换均不访问图标网站或 CDN。

普通图标使用 24×24 画布、1.25 描边、圆形端点和连接，以及 `currentColor`。商标使用填充轮廓；矢量主文件为 [reeflat-mark.svg](../../icon/reeflat-mark.svg)。修改商标时同步本包的 `reeflat-logo.svg`，不改变名称。

来源为 Lucide 0.577.0，固定提交 0ea8780434e2b4527dc860b18ff94883d080b59c。完整 ISC/MIT 通知保存在 [LICENSE](../../themes/reeflat-icons/LICENSE)，并通过 `license.svg` 的 metadata 随 .reeficon 分发。Reeflat 商标权利属于其所有者，不受 Lucide 授权覆盖。

修改 SVG 或 catalog 后执行 `node tool/build-icons.mjs --write`，更新 SDK 的派生内置目录和名称类型。`--check` 检查一致性。SDK 派生数据不单独修改。

可使用现有封包器：`node sdk/theme/pack.mjs build themes/reeflat-icons .local/build/reeflat-linear.reeficon`。Windows 构建自动将相同图标包与许可证放入发行目录，默认内置选择无需安装或复制到用户数据空间。

调用方式见 [插件 UI SDK](../sdk/UI.md)。已有工作空间的默认选择 `reeflat-default` 保持不变；其内置内容由此包提供。
