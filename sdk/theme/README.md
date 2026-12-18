# @reeflat/theme

Reeflat CSS 主题和图标包的作者工具。它只处理静态资源，不提供业务权限或脚本运行时。SDK 采用独立版本；包内 `view-tokens.json` 给出独立视图可接收的变量名称，不包含默认值，不是可执行模块。

```sh
reeftheme init my-theme
reeftheme build my-theme my-theme.reeftheme
```

编辑生成的 CSS 后，将包安装到宿主的主题页；图标包可通过 `reeftheme init my-icons icons` 单独创建。宿主根据明暗模式解析 Token；独立视图优先取得关键变量，超出预算的项略过，宿主标记 `limited`，其余可用项仍发送。主题应提供 CSS 后备值，不依赖 class 或内部 DOM。

[作者指南](https://github.com/Glaube-TY/Reeflat/blob/main/docs/sdk/THEME.md) · [Token 说明](https://github.com/Glaube-TY/Reeflat/blob/main/docs/sdk/TOKENS.md) · [稳定边界](https://github.com/Glaube-TY/Reeflat/blob/main/docs/sdk/STABILITY.md)。如需与当前包精确匹配，请查阅对应源码修订。
