# 从源码构建 Reeflat

在仓库根目录执行命令。使用 [工具链清单](../tool/platform-toolchain.json)锁定的 Node、npm、Go 和 Rust，以及仓库的依赖锁文件。

发布身份、数据延续和只读导航的固定边界见[发布身份登记表](RELEASE_IDENTITIES.md)。

## Web 与 Go

```sh
npm ci --ignore-scripts
npm run typecheck
npm run build:web
node tool/app-version.mjs --check
cd kernel
go build ./cmd/reeflat-kernel
```

Web 构建生成界面、表情和本机 API 文档。Go 内核嵌入平台声明。修改存储声明后，从仓库根运行 `node tool/build-kernel-platform.mjs --write`，再用 `--check` 核对。生成器使用锁定的 Go。

## 扩展信任与启动救援

每台设备按安装身份和空间保存一次信任。首次打开集市或主动安装有效 ZIP 时可确认。同步到达的第三方扩展先标记为待信任。信任后仅加载已启用且兼容的扩展。

先完全退出应用。Windows 也需退出托盘。以下参数在冷启动时生效。

- Windows 开发包用 `build/windows-dev/ReeflatDev.exe --safe-mode`。可同时指定 `--workspace <绝对目录>`。冷启动时按住 `Shift` 可选择普通重启、安全模式重启或关闭。托盘唤醒和 `--silent` 静默启动不显示启动窗。
- Android 向主活动传入布尔值 `safe-mode`。例如 `adb shell am start -n app.reeflat.mobile/.MainActivity --ez safe-mode true`。
- Docker 参见[容器救援](DOCKER.md#扩展信任与安全模式)。

安全模式在重启后生效。同一宿主的所有空间共用本机模式。内置模块正常加载，外观使用官方默认值。第三方面板暂时显示占位，布局保持不变。

进入安全模式后，打开扩展设置。停用或卸载故障包，再退出安全模式。进入和退出都保留本机信任及共享启用选择。手动停用和卸载会同步。事故抑制只针对本机的可疑扩展及其包摘要。

## Windows 开发包

使用 PowerShell 7、Visual Studio x64 C++ Build Tools、Rustup 和 WebView2。将锁定的 Node、npm 和 Go 放入当前终端的 PATH。也可运行 `./tool/bootstrap-platform.ps1` 安装仓库内的锁定工具。

```powershell
$toolchain = Get-Content -Raw tool/platform-toolchain.json | ConvertFrom-Json
rustup toolchain install $toolchain.rust --profile minimal --component rustfmt
$env:RUSTUP_TOOLCHAIN = $toolchain.rust
npm run build:windows
```

开发包在 `build/windows-dev/ReeflatDev.exe`。可直接打开空间选择界面，或用 `--workspace <绝对目录>` 打开现有空间。开发包与安装版使用独立的索引、WebView2 和通知身份。同一数据空间由一个运行中的宿主独占。

Windows 构建默认使用 `build/.work`。需要单独的编译目录时，将 `REEFLAT_BUILD_DIR` 设为自己管理的绝对目录。输出仍在 `build/`。替换开发包前正常退出旧进程。

## Android 开发包

在 Windows 使用 JDK 21、Gradle 8.14、Android SDK 36 和 Build Tools 36.0.0。安装工具链清单中的 NDK。通过 `./tool/bootstrap-platform.ps1` 准备构建脚本使用的仓库内 npm 和 Go。设置 `JAVA_HOME`、`ANDROID_HOME`、`ANDROID_NDK_HOME` 和 `GRADLE_HOME`，值为当前机器上的工具目录。

```powershell
npm run build:android
```

开发 APK 位于 `build/android/reeflat.apk`，采用调试签名。它只含 arm64-v8a，要求 Android API 24 及有效的 Chromium 114 或更高版本 WebView。用相同包名和签名覆盖安装以保留应用数据。

## 版本演进准则

1. 用软件版本判断宿主兼容性。扩展必须声明 `minAppVersion`。插件自身的发行版本只标识发布内容。
2. 优先添加可选字段。缺省行为保持不变。新功能无法降级时，提高最低软件版本。
3. 展示信息可回退。权限、身份、签名和写入校验须严格。遇到未知安全要求时拒绝操作。禁止删除字段后重试。
4. 从能力目录查询当前可用能力。调用前核验授权。禁止按软件版本推断权限。
5. 基线结构号长期固定为 `1`。仅不可逆的破坏性变更可申请升号。先通过 RFC 评审。清单的 `format` 与 `storage.format` 独立。插件数据迁移使用 `dataSchemaVersion`。
6. 每次发版都对照基线运行黄金向量。覆盖最低版本、预览版排序、旧格式拒绝、迁移和防降级。检查内置清单与示例的版本投影。

## 发版

`tool/app-version.json` 定义产品版本、Android 版本号与发布频道。手动同步前，核对已批准的版本和 Android 编号。两个参数必须与该文件一致。写入前，脚本列出各文件的原值和目标值。

```powershell
node tool/app-version.mjs --write --confirm-version <version> --confirm-android-code <code>
```

正式发布前，先预览投影清单。核对版本、编号和基线提交。发布与恢复均需传入这三个批准值。恢复时沿用原计划的基线完整 SHA。基线变化后须重新核对。

```powershell
npm run release -- --dry-run --channel stable --version 0.1.0
npm run release -- --channel stable --version 0.1.0 --confirm-version 0.1.0 --confirm-android-code <code> --confirm-base <sha> --summary "更新摘要" --notes-file public-notes.md --publish
npm run release -- --resume v0.1.0 --confirm-version 0.1.0 --confirm-android-code <code> --confirm-base <sha>
npm run release -- --prune-r2 --channel stable --keep 2 --dry-run
npm run release -- --prune-r2 --channel stable --keep 2 --apply "<fingerprint>"
```

以上版本号仅作命令示例。交互式发版默认选择正式版。无后缀版本设为 GitHub Latest。带 `-rc.N` 的版本设为 Prerelease。Android 版本码跨渠道递增。脚本复用 Windows 和 Android 发行构建。指定 `REEFLAT_RELEASE_EDITOR` 可选择更新说明编辑器。

发版前准备 Windows 与 Android 工具链，并登录有 Reeflat 发布权限的 GitHub CLI。正式签名材料及 R2 配置放在用户目录的 `.reeflat-release-keys`。使用已有的 `windows-release.key`、配套公钥和口令文件、`android-release.jks`、Android 口令文件与 `r2.env`。R8 映射保存在本机构建目录。Windows 系统可能提示 SmartScreen。

从与远端对齐的干净 `main` 启动。脚本固定提交并验签，随后上传 GitHub 草稿与 R2 版本资产。GitHub 发布后按条件切换 R2 活动清单。清单在 `reeflat` 中声明 `format: "reeflat-release"` 与 `schema: 1`。正式版与预览版各用 `updates/v1/<渠道>/latest.json`。本地、GitHub 与 R2 的资产校验通过后，脚本才清理本次发布频道的 R2 旧包。

`--keep N` 按语义化版本保留最新 N 版，默认为 2，最少为 1。正式版与预览版分别排序。所有在线频道清单引用的版本均受保护。工具只读检查历史 `updates/v2/{stable,preview}/latest.json` 和 `updates/preview/latest.json`。旧入口缺失时跳过。源站和公开入口不一致时停止清理。工具只处理 `releases/v<版本>/` 下与该版本匹配的发行文件。它不会删除频道清单或 GitHub 归档。

单独清理时，先用 `--prune-r2 --dry-run` 核对版本、对象键和预计释放字节数。将输出的 `fingerprint` 值填入 `--apply` 后执行。省略 `--apply` 时只读。清单或盘点结果变化后需重新预演。删除前，工具将旧包逐项与 GitHub 归档的大小和 SHA-256 比对。每次删除后会回读源站。若清理中断，先核对日志中的删除意图和源站状态，再单独预演剩余对象。

发版计划和摘要位于忽略的 `build/release-staging/`。失败时保留原资产，用同标签续跑。若中断留下锁，先核实锁中的进程已退出，再清除锁文件。镜像诊断可用 `node tool/release-r2.mjs -- <资产目录> --verify`。开发版与便携版通过下载页更新。早期安装可从[正式发布页](https://github.com/Glaube-TY/Reeflat/releases/latest)手动覆盖。

## Docker 与贡献

在仓库根运行 `docker compose build reeflat`。数据卷、访问配置和更新步骤见 [Docker 部署](DOCKER.md)。

公开 CI 手动核对 Linux 源码和 Windows 开发构建。提交前执行受影响入口的检查。涉及安装、权限和数据恢复时，同时验证实际宿主及可恢复性。界面和扩展遵循[界面规范](DESIGN.md)、[数据契约](DATA.md)与[插件 SDK](PLUGIN_SDK.md)。

### 更新与权益公钥轮换

Windows 安装包按内置 `tool/windows-update-keys.json` 选择 Minisign 公钥。旧单钥清单固定使用 `legacyKeyId`；新清单在 `reeflat.requiredFeatures` 声明 `windows-key-id@1`，并在 `platforms.windows-x86_64.keyId` 标出签名键。清单不能提供信任公钥。先发布能识别新公钥的客户端，再切换签名；用 `REEFLAT_WINDOWS_SIGNING_KEY_ID` 选择已预置的热签或恢复公钥，密钥材料仍在受保护位置。恢复公钥需事先安全登记，未配置的槽不能验签。退役公钥标记 revoked 或提高最低代次。离线旧客户端无法保证即时撤销；失陷时通过独立可信渠道重新获取客户端。

权益 Ed25519 验签公钥列表来自配置的 HTTPS 发行方或先前验证后保存的受保护凭证，不能从权益证明自行导入。未签名的 keyId 只用于定位，实际核对原始签名字节与声明。旧单钥来源归在第一代。`{"keys":[...],"minGeneration":N}` 中的下限由可信服务提供；同一运行期连接不接受已观察下限回退。重启后以新版编译策略或重新获取的可信服务状态为准，不将此保障描述为永久离线撤销。市场索引、发布者与权益、安装器均属独立用途；市场角色目前仅是契约预留，Android APK 继续由 Android 签名证书控制。
