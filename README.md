# Reeflat 0.0.1 抢先版

Reeflat 是本地优先的个人工作平台。用工作台组织笔记、任务、文件、日历、记账、日记和灵感。可安装插件、切换 CSS 主题，并按需启用 AI 助理。

## 下载与运行

| 平台 | 获取方式 | 要求 |
| --- | --- | --- |
| Windows | [安装器和便携 ZIP](https://github.com/Glaube-TY/Reeflat/releases/tag/v0.0.1) | x64 和 WebView2。安装器会引导安装缺失的 WebView2。便携版解压后运行 Reeflat.exe。 |
| Android | [arm64 APK](https://github.com/Glaube-TY/Reeflat/releases/tag/v0.0.1) | Android 7.0 或更新版本，系统 WebView 使用 Chromium 114 或更高版本。通过系统安装器手动安装。 |
| Docker | [从源码构建与部署](docs/DOCKER.md) | 支持对应架构的 Linux 容器宿主。容器同时提供浏览器工作台和数据中枢。 |

下载后对照版本页的 `SHA256SUMS.txt` 核对文件。Windows 可能显示 SmartScreen 提示。已安装同号抢先版时，先退出旧应用，再用对应正式包手动覆盖。便携版始终使用手动更新。

## 开始使用

1. 打开应用。Windows 首次启动时选择数据目录，或选一个空目录创建空间。Android 由应用管理本机空间。Docker 使用持久卷。
2. 从「开始使用」新建笔记或任务。按需添加工作台组件。
3. 本机读写可离线使用。需要在设备间同步时，在「账号与同步」查看中枢、设备及会员设置。

一个数据空间包含业务内容、设置和扩展。安装目录与业务数据分开。备份、恢复及同步范围见[数据契约](docs/DATA.md)和[同步设计](docs/SYNCHRONIZATION.md)。

## 抢先版范围

当前提供 Windows、Android 和 Docker。macOS、iOS 及鸿蒙暂未发布。浏览器工作台按宿主能力显示操作。插件、主题和外部接口继续遵守空间权限。

## 开发和反馈

- 插件作者从[插件 SDK](docs/PLUGIN_SDK.md)和[示例](docs/examples/PLUGINS.md)开始。
- 源码构建见[开发指南](docs/DEVELOPMENT.md)。平台结构见[总体架构](docs/ARCHITECTURE.md)。
- 反馈问题时附平台、操作步骤及脱敏诊断。打开「设置 → 关于 → 预览脱敏诊断」导出文件。[GitHub Issues](https://github.com/Glaube-TY/Reeflat/issues)
- 源码采用 [MIT 许可](LICENSE)。随包分发的第三方组件带有[许可与声明](apps/web/public/licenses/)。
