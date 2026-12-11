# 从源码构建 Reeflat

在仓库根目录执行命令。使用 [工具链清单](../tool/platform-toolchain.json)锁定的 Node、npm、Go 和 Rust，以及仓库的依赖锁文件。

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

## 抢先版发行

`tool/app-version.json` 定义产品版本、Android 版本号与发布频道。修改后运行 `node tool/app-version.mjs --write` 同步各宿主与锁文件。正式构建从干净的同一提交执行。

```powershell
npm run build:windows -- --release
npm run build:android -- --release
```

- **Windows**。在进程环境提供 `TAURI_SIGNING_PRIVATE_KEY` 的仓库外绝对路径与 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`。Tauri 配置使用配套 Minisign 公钥。输出到 `build/windows-release/`，包含当前用户 NSIS、更新签名和便携 ZIP。
- **Android**。提供 `REEFLAT_ANDROID_KEYSTORE` 的外部绝对路径、`REEFLAT_ANDROID_STORE_PASSWORD`、`REEFLAT_ANDROID_KEY_ALIAS` 和 `REEFLAT_ANDROID_KEY_PASSWORD`。输出到 `build/android-release/`。发布前核对包名、版本代码、ABI、R8 与签名证书。mapping 由发行方私有保存。
- **清单**。以 `node tool/release-preview.mjs build/windows-release build/android-release latest.json release-notes.md` 生成频道清单。脚本要求两端使用同一干净源码提交。脚本同时生成 `SHA256SUMS.txt`。先核对安装包、签名、APK 和 ZIP 的摘要。
- **分发**。GitHub 发布版本资产与 `preview/latest.json` 后，执行 `node tool/release-r2.mjs -- <已发布资产目录> --env-file <仓库外配置>` 同步 R2。脚本核对 GitHub 摘要与清单字节。版本对象经公开下载校验后，再更新 R2 的 `/updates/preview/latest.json`。加 `--verify` 可复核公网镜像。凭据可通过进程环境提供。

已发布安装版使用同一签名身份续发。Windows 的 Minisign 用于验证更新包。0.0.1 的安装器可能显示 SmartScreen 提示。新版本须高于已装版本，才能由应用提供更新。便携版、开发版和同号重发使用手动下载。

## Docker 与贡献

在仓库根运行 `docker compose build reeflat`。数据卷、访问配置和更新步骤见 [Docker 部署](DOCKER.md)。

公开 CI 手动核对 Linux 源码和 Windows 开发构建。提交前执行受影响入口的检查。涉及安装、权限和数据恢复时，同时验证实际宿主及可恢复性。界面和扩展遵循[界面规范](DESIGN.md)、[数据契约](DATA.md)与[插件 SDK](PLUGIN_SDK.md)。
