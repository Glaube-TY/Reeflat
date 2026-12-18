# @reeflat/theme

Reeflat 静态主题的作者工具。它只处理静态资源，不提供业务权限或脚本运行时。SDK 采用独立版本；包内 `view-tokens.json` 给出独立视图可接收的变量名称，不包含默认值，不是可执行模块。

```sh
reeftheme init my-theme
reeftheme build my-theme package.zip
```

在 `plugin.json` 中显式填写 `version`。`appearance.entry` 指向 CSS。`appearance.icons` 将语义名映射到图片。所有运行资源都列入 `appearance.resources`。纯图标主题将样式入口设为 `null`，并移除 CSS 和字体。主题可声明 `url`、`author`、`readme`、`appIcon` 和 `preview`。使用 `pack(source, output, {market: true})` 校验市场要求。宿主根据明暗模式解析 Token；独立视图优先取得关键变量，超出预算的项略过，宿主标记 `limited`，其余可用项仍发送。主题应提供 CSS 后备值，不依赖 class 或内部 DOM。

[作者指南](https://github.com/Glaube-TY/Reeflat/blob/main/docs/sdk/THEME.md) · [Token 说明](https://github.com/Glaube-TY/Reeflat/blob/main/docs/sdk/TOKENS.md) · [稳定边界](https://github.com/Glaube-TY/Reeflat/blob/main/docs/sdk/STABILITY.md)。如需与当前包精确匹配，请查阅对应源码修订。
