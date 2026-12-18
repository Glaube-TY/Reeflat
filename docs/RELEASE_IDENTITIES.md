# 发布身份登记表

本表区分**可安装产品的身份**、开发验收身份和仅预留的名称。软件版本及 Android 构建序号以 [app-version.json](../tool/app-version.json) 为准。构建入口见[开发说明](DEVELOPMENT.md)，扩展包和 SDK 的独立兼容边界见[SDK 稳定边界](sdk/STABILITY.md)。

| 目标 / 状态 | 固定坐标与兼容约束 |
| --- | --- |
| Windows / implemented | 正式产品名 `Reeflat`，应用标识 `app.reeflat.desktop`，主程序 `Reeflat.exe`。NSIS 采用 `currentUser`，卸载登记按 ProductName；改产品名可能使旧安装不能原位接续。开发产品 `Reeflat Dev` / `app.reeflat.desktop.dev` / `ReeflatDev.exe` 使用独立身份与配置，不是正式安装升级来源。Minisign 校验更新包是否由受信发布者签发；它不等于 Windows Authenticode 对 EXE 或安装器的代码签名，也不代表系统信任状态。见[构建器](../tool/build-desktop.mjs)及 [NSIS 模板](../apps/desktop/src-tauri/nsis/installer.nsi)。 |
| Android / implemented | `app.reeflat.mobile`，`arm64-v8a`，minSdk 24；目前 debug 与 release **同包名**，不能视为可安全并装。升级需核对包名、签名者集合及版本；不能用调试签名覆盖正式安装。每次对外发布使用严格递增且不复用的 `versionCode`，不由显示版本字符串推断。本表不变更包名或签名。见[构建配置](../apps/android/app/build.gradle)。 |
| Docker / NAS / implemented | Compose 服务 `reeflat`，默认本地构建镜像 `reeflat:local`（不是远端仓库承诺），命名卷 `reeflat-data:/data`，Root 为 `/data/root`，容器端口 `8787`。默认端口映射绑定宿主回环；Compose 项目名会影响卷的实际名称。首次需显式初始化；常规启动即使带 `--auto-create` 也拒绝在意外空卷上重建。不要用换卷来“修复”已有部署。见 [Compose](../docker-compose.yml) 和 [Docker 说明](DOCKER.md)。 |
| Web / implemented；macOS / reserved | Web 工作台随 Docker 服务同源提供，不是另一个云端安装身份。协议、主机或端口改变会改变 origin，浏览器本地偏好与会话不能假定沿用。macOS 仅预留，本表不宣称已有获验收的发行包、签名或公证身份。 |

## 只读导航：冻结的文法，不是注册公告

唯一规范形式为 `reeflat://open/v1/spaces/{spaceId}/views/{viewId}`。目前只定义解释边界，**未注册** OS 处理器；Windows 注册表、Tauri 协议、Android intent-filter 及其他平台唤起行为不在本约定的实现范围。

- 整条输入必须与该 ASCII 形式逐字符匹配；协议、主机 `open` 与固定路径均小写。无 userinfo、端口、query、fragment、额外段、尾斜线、反斜线或百分号编码。不先解码或规范化成另一条可接受的链接。
- `spaceId` 是已有且当前用户获准使用的数据空间 ID：36 字节小写规范 UUIDv7，连字符分组 8-4-4-4-12，版本 7、variant 为 8/9/a/b。不把显示名称、目录或路径当 ID。
- `viewId` 是只读导航注册表中唯一可解析的、不含路径的视图标识。采用现有机器 key 的小写 ASCII 文法 `[a-z][a-z0-9]*([._-][a-z0-9]+)*`，最多 128 字节；还必须在目标空间的可访问注册表中**精确且唯一**匹配。不是任意插件内的同名 `main`、操作名、脚本、URL 或文件。未登记、重复或不可用时拒绝，不猜测目标。
- 所有未知动作、外部 URL、文件路径、令牌、脚本及可执行参数均拒绝。匹配文法只允许定位已获准的现有视图；不自动加入空间、创建面板、写数据、登录、授权、安装或运行任意动作。缺少空间、会话或权限时只报告不可用，不顺带修复或放宽权限。
