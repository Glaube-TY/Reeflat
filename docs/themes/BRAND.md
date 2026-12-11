# 品牌与图标资源

本目录保存Reeflat品牌与图标源资源。Windows、Android和Web使用各平台要求的导出格式，保留合法许可和清晰尺寸，不把开发截图或验证报告打包为应用资源。

外置图标包通过声明、受控资源映射和统一安装身份加载，主题按需消费。具体能力见 [插件契约](../PLUGIN_SDK.md) 与 [界面规范](../DESIGN.md)。

发行产物包含平台图标和品牌资源。资源随[平台构建](../DEVELOPMENT.md)生成。

Windows 构建从 reeflat-mark.svg 品牌矢量生成 16/24/32/48/64/128/256 多尺寸 ICO，程序标志使用固定亮蓝色 #2d85f2，兼顾浅色与深色系统背景。ICO 随桌面壳打包并写入 EXE 图标资源；窗口、任务栏与托盘复用该图标。源码不保留另一份手工绘制的 ICO。

品牌标志的可编辑矢量为 [reeflat-mark.svg](../../icon/reeflat-mark.svg)，按现有 PNG 轮廓重绘，使用 currentColor，支持颜色和尺寸调整；平台图标名为 `reeflat-logo`。内置线性图标包见 [Reeflat 线性](ICONS.md)。
