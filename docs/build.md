# 构建基线

飞牛原生包请参阅 [fnOS 构建与校验](fnos.md#构建与校验)。

## 工具链

使用 [NSH v0.12.0 官方发布包](https://github.com/longbridge/nsh/releases/tag/v0.12.0)。
源提交为 `7b4d3a743925613d6b709ed111032741c7f49383`。
解压前核对 SHA-256。

| 发布文件 | SHA-256 |
| --- | --- |
| nsh-windows-x86_64.zip | `d2301b25c0356f74ff3fdbcf738a527f0eaec168ede43b5263639e7460073430` |
| nsh-web.tar.gz | `40ea13cb20c3de7aa9c103f639432f640dee311004269d7ddad4e6844d29136a` |
| nsh-linux-x86_64.tar.gz | `51bfac1ad4a0cda659142aa786fb90de2f141ef26c8c93571348c13a9a693cb0` |
| nsh-embed-android.zip | `ee26cd193524c8117a3e01326942d1c3b61872ddf0dd88f1b31b57998711cf1c` |

将 Windows 和 Web 包解压到同一目录。
核对 `nsh/bin/nsh.exe` 的 SHA-256。
`168b7b7b90958e200042fcaa034db5e4ec73e8e81057e4d2fa455e92068560c0`。
将 `nsh/bin/nsh.exe` 的绝对路径赋给 `REEFLAT_NSH`。
`nsh --version` 应显示 `nsh 0.12.0 (7b4d3a7)`。
Android 使用发行版 `nsh-embed-android/nsh.aar`。
将其绝对路径赋给 `NSH_AAR`。
该文件的 SHA-256 为
`f9d79d331e4008af5cd6420c71048f9b5a4160ef0ceeabe5c6a1fe8219ec9f3c`。

| 组件 | 基线 |
| --- | --- |
| Rust 和 Cargo | 1.100.1，Windows x64 MSVC，edition 2024 |
| NSH 桌面库 | 精确锁定 0.12.0，关闭默认功能，启用 js、plot、svg、editor、webp |
| NSH TSX | CLI 内置打包器，类型检查使用 TypeScript 7.1.2 |
| Node | 24.18.0 可选，应用运行无需 Node |
| Android | JDK 17、Gradle 8.14、AGP 8.13.0、NDK 28.2.13676358 |
| Android 平台 | minSdk 26、compileSdk 和 targetSdk 36、arm64-v8a |

## 共享工作台

从仓库根目录执行。
首次构建前安装工作台和表情工具的锁定依赖。
表情工具生成目录索引、许可和分片图像。
目录索引、图像和整包摘要必须匹配。
桌面编译前必须先生成原生包。
每次修改 TSX 后都要重新生成。

```sh
npm ci --ignore-scripts
npm ci --prefix tools/emoji --ignore-scripts
node tools/emoji/build.mjs
cd apps/ui
"$REEFLAT_NSH" build -o dist/native
"$REEFLAT_NSH" check
"$REEFLAT_NSH" test
"$REEFLAT_NSH" package --target web -o dist/web
cd ../..
node tools/emoji/build.mjs apps/ui/dist/native apps/ui/dist/web/Reeflat
cargo fmt --check
cargo test --workspace --locked
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

两端使用同一份原生包。
将原生包的 assets 目录随桌面程序分发。
网页装配步骤同时登记 NSH 的资源映射。
Windows 嵌入 `bundle.js` 和权限清单。
Android 打包 `bundle.nshc` 和权限清单。
主视图按权限清单调用宿主。
[外部插件](workbench.md)使用独立的权限上限。
语义名称在 `apps/ui/icons/catalog.json` 中定义。
每个名称对应同目录的同名 SVG。

## Windows

先用[空间命令](storage.md)创建空间。
调试时可将 `REEFLAT_SPACE` 设为空间绝对路径。
先将 `apps/ui/dist/native/assets` 复制到可执行文件旁。
保留 `assets` 目录名和内部结构。
执行 `cargo run --locked -p reeflat-desktop`。
同一空间只能有一个写入进程。
托盘图标可恢复窗口。关闭主窗会退出。
宿主不启用 NSH 更新器。

### 安装包和便携包

将 `REEFLAT_NSH` 和 `REEFLAT_NSIS` 分别设为 NSH 与 MakeNSIS 的绝对路径。
`REEFLAT_WINDOWS_OUTPUT` 指向尚不存在的输出目录。使用 NSIS 3.13。
运行 `node tools/build-windows.mjs --development` 或 `node tools/build-windows.mjs --release`。
构建前清除开发空间和预览服务覆盖变量。
发布前检查应用、安装器、ZIP、`SHA256SUMS.txt` 和 `build-info.json`。

默认不签 Authenticode。首次运行可能触发 SmartScreen。
可通过 `REEFLAT_AUTHENTICODE` 指定外部签名程序的绝对路径。
程序以待签文件路径为唯一参数，分别签应用和最终安装器。
任何一步失败必须返回非零。打包后独立核验签名及时间戳。

## Web 与无界面服务

执行 `cargo build --locked -p reeflat-server`。
按[服务部署说明](workbench.md)配置运行模式和密钥。
本机健康检查使用 `reeflat-server --healthcheck`。
请在可信局域网内通过 HTTP 访问 Docker 工作台。

## Android

安装 SDK 36、Build Tools 36.0.0 和指定 NDK。
设置 `ANDROID_HOME`、`JAVA_HOME` 和 `NSH_AAR`。
在 Windows 上用 PowerShell 执行。

```powershell
rustup target add aarch64-linux-android
$bin = Join-Path $env:ANDROID_HOME 'ndk/28.2.13676358/toolchains/llvm/prebuilt/windows-x86_64/bin'
$env:CC_aarch64_linux_android = Join-Path $bin 'aarch64-linux-android26-clang.cmd'
$env:AR_aarch64_linux_android = Join-Path $bin 'llvm-ar.exe'
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $env:CC_aarch64_linux_android
cargo build --locked --target aarch64-linux-android -p reeflat-android
gradle --no-daemon -p apps/android :app:assembleDebug
```

调试包使用 `app.reeflat.mobile.dev`，正式包使用 `app.reeflat.mobile`。
Java 命名空间和 JNI 符号不变。两种包只从各自的 Cargo 目录取库。
构建前生成当前源码的 NSH 原生资源。签名变量用安全环境或用户级 Gradle 属性提供。
`REEFLAT_ANDROID_STORE_FILE` 为仓库外密钥库绝对路径。
其余为 `REEFLAT_ANDROID_STORE_PASSWORD`、`REEFLAT_ANDROID_KEY_ALIAS`
与 `REEFLAT_ANDROID_KEY_PASSWORD`。不要将密码放入命令行或仓库。

```powershell
cargo build --release --locked --target aarch64-linux-android -p reeflat-android
gradle --no-daemon -p apps/android :app:assembleRelease
```

用 aapt2 和 apksigner 核对包名、版本、ABI、不可调试和 v2/v3 签名。
对拍 APK 中的 JNI 库与 release 原始字节。缺库或缺签名应停止构建。
永久安装证书必须离线备份。旧同名异签或高版本码安装不能直接覆盖。
不能为了换包卸载仍有数据的应用。
