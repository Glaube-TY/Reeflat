<div align="center">
  <img src="themes/reeflat-icons/reeflat-logo.svg" alt="Reeflat 标志" width="64" height="64">
  <h1>Reeflat</h1>
  <p>
    <a href="https://github.com/Glaube-TY/Reeflat/releases/latest"><img src="https://img.shields.io/github/v/release/Glaube-TY/Reeflat" alt="最新正式版"></a>
    <a href="LICENSE"><img src="https://img.shields.io/github/license/Glaube-TY/Reeflat" alt="MIT 许可"></a>
    <img src="https://img.shields.io/badge/平台-Windows%20%7C%20Android%20%7C%20Docker-295ea8" alt="支持 Windows、Android 和 Docker">
  </p>
  <p>用本地优先的工作台组织笔记、任务与日常资料。</p>
  <p>
    <a href="https://github.com/Glaube-TY/Reeflat/releases/latest">下载最新版本</a> ·
    <a href="https://github.com/Glaube-TY/Reeflat/issues">问题反馈</a> ·
    <a href="docs/DEVELOPMENT.md">开发文档</a>
  </p>
</div>

## 核心功能

- **工作台** · 自由组合笔记、任务、文件、日历、记账、日记和灵感。
- **本地数据** · 日常读写支持离线。通过自托管中枢同步多个设备。
- **扩展** · 安装插件和 CSS 主题。按需接入 AI 助理。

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

源码采用 [MIT 许可](LICENSE)。随包分发的组件见[第三方许可](apps/web/public/licenses/)。

反馈时请附平台、复现步骤和「设置 → 关于」中的脱敏诊断。[GitHub Issues](https://github.com/Glaube-TY/Reeflat/issues)
