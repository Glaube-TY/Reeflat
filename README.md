# Reeflat

Reeflat 是本地优先的个人工作平台。
它结合个人数据管理、数据可视化与 AI。
个人数据归入用户控制的空间。
可视化组件展示数据。
AI 将支持跨模块分析与自动化。

## 当前进度

0.0.1 使用 NSH 与 Rust。
[工作台宿主](docs/workbench.md)提供启动界面。
完整工作台界面仍在开发中。
内核提供稀疏记录、文件、插件和离线导出。

当前仅支持新空间。
请勿指向已有产品的数据目录。
开发环境支持[局域网同步和附件](docs/sync.md)。
Windows 支持[账号验签与安全维护](docs/maintenance.md)。
AI 和扩展市场尚未接入。
示例服务仅供开发验证。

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
[NSH](https://github.com/longbridge/nsh/releases/tag/v0.10.1) 由 Longbridge 提供，采用 [Apache-2.0](LICENSE-NSH)。
[图标目录](apps/ui/icons/catalog.json)保留来源及语义名称。
Lucide 图标遵循[原始许可](apps/ui/icons/LICENSE)。
接口文档内置 Swagger UI 5.34.1。
参见[许可](crates/reeflat-sync/src/docs/LICENSE)与[第三方声明](crates/reeflat-sync/src/docs/swagger-ui-bundle.js.LICENSE.txt)。
