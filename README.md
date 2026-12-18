<div align="center">
  <img src="themes/kestrel-web/icons/reeflat-logo.svg" alt="Reeflat 标志" width="64" height="64">
  <h1>Reeflat</h1>
  <p>
    <a href="https://github.com/Glaube-TY/Reeflat/releases/latest"><img src="https://img.shields.io/github/v/release/Glaube-TY/Reeflat" alt="最新正式版"></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--only-blue" alt="AGPL-3.0-only 许可"></a>
    <img src="https://img.shields.io/badge/平台-Windows%20%7C%20Android%20%7C%20Docker-295ea8" alt="支持 Windows、Android 和 Docker">
  </p>
  <p>Reeflat 是把个人数据管理、可视化组件和 AI 结合起来的本地优先个人工作平台。</p>
  <p>
    <a href="https://github.com/Glaube-TY/Reeflat/releases/latest">下载最新版本</a> ·
    <a href="https://github.com/Glaube-TY/Reeflat/issues">问题反馈</a> ·
    <a href="docs/DEVELOPMENT.md">开发文档</a>
  </p>
</div>

## 核心功能

- **空间**：数据进入你控制的本地空间。日常读写可以离线；多设备可配置自托管同步。
- **插件与组件**：插件按声明的权限采集、整理数据，组件把结果呈现在工作台。笔记与任务是内置模块示例，并不是平台的边界。
- **AI 协作**：按需接入助理。它通过与其他客户端相同的受控接口访问数据和请求操作，没有额外的空间权限。

## 下载与部署

| 平台 | 获取方式 | 要求 |
| --- | --- | --- |
| Windows | [安装器和便携 ZIP](https://github.com/Glaube-TY/Reeflat/releases/latest) | x64 和 WebView2。便携版解压后运行 Reeflat.exe。 |
| Android | [arm64 APK](https://github.com/Glaube-TY/Reeflat/releases/latest) | Android 7.0 或以上。WebView 需 Chromium 114 或以上。 |
| Docker | [最新版本源码](https://github.com/Glaube-TY/Reeflat/releases/latest) · [自托管指南](docs/DOCKER.md) | Linux 容器宿主和持久卷。提供浏览器工作台与同步中枢。 |

下载后可用发布页的 `SHA256SUMS.txt` 核对文件。已安装旧版时，可使用相同签名的新版本原位覆盖。

## 数据与扩展

Windows 首次运行时选择数据目录。Android 管理本机数据空间。Docker 通过持久卷保留数据。备份、恢复和设备同步见[数据契约](docs/DATA.md)与[同步设计](docs/SYNCHRONIZATION.md)。

扩展使用公开权限与接口。插件作者可从[插件 SDK](docs/PLUGIN_SDK.md)和[示例](docs/examples/PLUGINS.md)开始。

## 许可与反馈

主程序及未标明其他许可的项目自有代码采用 [AGPL-3.0-only](LICENSE)，即仅 GNU Affero GPL 第 3 版。此前按 MIT 提供的版本仍可按其原条款使用；保留[原许可声明](apps/web/public/licenses/Reeflat-prior-MIT.txt)。

[Plugin SDK](sdk/plugin/LICENSE) 与 [Theme SDK](sdk/theme/LICENSE) 的自有代码各自采用 MIT。第三方库、字体、图标与表情保留原许可和署名，包括 Noto Sans SC（OFL）、Lucide/Feather（ISC/MIT）及随包数据的 Unicode 条款。安装后可在「设置 → 关于 → 开源许可」查看，亦可查阅[随包许可](apps/web/public/licenses/)。

独立插件通过公开协议或 SDK 与宿主通信时，作者可为其自有部分选择合适的许可；复制宿主实现或再分发第三方素材时，仍须遵守相应条款。这是工程交互边界说明，不替第三方授予权利。

普通贡献见[贡献指南](CONTRIBUTING.md)，疑似漏洞见[安全报告说明](SECURITY.md)。

反馈时请附平台、复现步骤和「设置 → 关于」中的脱敏诊断。[GitHub Issues](https://github.com/Glaube-TY/Reeflat/issues)
