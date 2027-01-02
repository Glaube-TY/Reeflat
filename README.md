# Reeflat

Reeflat 是本地优先的个人工作平台。
你可以将笔记、任务和其他组件放在同一工作台。数据保存在你选择的空间中。助理可在配置可用模型后使用。

## 使用

- [Docker 部署与冷备恢复](docs/docker.md)
- [飞牛 fnOS 原生安装与恢复](docs/fnos.md)
- [工作台](docs/workbench.md)：在 Windows、Android 或网页打开空间。
- [空间与离线数据](docs/storage.md)：检查点、恢复和导出。
- [局域网同步和附件](docs/sync.md)：连接你已配置的同步中枢。
- [Windows 账号与维护](docs/maintenance.md)：查看账号验证、更新和恢复条件。

请先创建 Reeflat 空间。不要把其他产品已使用的数据目录当作新空间。可以在扩展设置中管理已安装的插件和主题；扩展市场目前不提供下载。

## 仓库目录

| 目录 | 职责 |
| --- | --- |
| `crates/reeflat-contract` | 版本、操作、回执、错误码和信任键 |
| `crates/reeflat-core` | 空间、组提交、冷包、附件和无界面作业 |
| `crates/reeflat-sync` | 网络入口、凭据保护与空间命令 |
| `crates/reeflat-server` | HTTP 接口、事件流和 Web 静态托管 |
| `apps/ui` | 共享 NSH TSX、主题与语义图标 |
| `apps/desktop` | Windows 宿主与内嵌 AppView |
| `apps/android` | Android 8.0 及以上的 NshView 和 JNI 桥 |

请先阅读[构建说明](docs/build.md)。
[空间与离线数据](docs/storage.md)介绍检查点、恢复和导出。
另见[贡献指南](CONTRIBUTING.md)和[安全说明](SECURITY.md)。

## 许可

Reeflat 采用 [AGPL-3.0-only](LICENSE)。
[NSH](https://github.com/longbridge/nsh/releases/tag/v0.12.0) 由 Longbridge 提供，采用 [Apache-2.0](LICENSE-NSH)。
[图标目录](apps/ui/icons/catalog.json)保留来源及语义名称。
Lucide 图标遵循[原始许可](apps/ui/icons/LICENSE)。
接口文档内置 Swagger UI 5.34.1。
参见[许可](crates/reeflat-sync/src/docs/LICENSE)与[第三方声明](crates/reeflat-sync/src/docs/swagger-ui-bundle.js.LICENSE.txt)。
