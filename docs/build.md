# 0.0.1 构建基线

## 工具链

使用 [NSH v0.11.0 官方发布包](https://github.com/longbridge/nsh/releases/tag/v0.11.0)。
源提交为 `02c8f4fbae450c705340178e1ce34e49a44961c8`。
解压前核对 SHA-256。

| 发布文件 | SHA-256 |
| --- | --- |
| nsh-windows-x86_64.zip | `3872f4cb9644823488c3324f5f98fb683cda577813d0f3163d3d110a228822f6` |
| nsh-web.tar.gz | `f40b0face8d8f6cbe5e2f0a1a9aa76c3906d915b2d586dafd8b25ce10572b10d` |
| nsh-embed-android.zip | `b241c14a66efad45cc1ae0eab13db18245f201ba8e853934e26f4dd0cce7820b` |

将 Windows 和 Web 包解压到同一目录。
核对 `nsh/bin/nsh.exe` 的 SHA-256。
`80a705760eea8aec34251ca726e220e38644d10d1994a5b9705598deeb3fede9`。
把其中的 `nsh/bin` 加入当前终端的 PATH。
`nsh --version` 应显示 `nsh 0.11.0 (02c8f4f)`。
Android 使用发行版 `nsh-embed-android/nsh.aar`。
将其绝对路径赋给 `NSH_AAR`。
该文件的 SHA-256 为
`68873adde0b0eadcfe08c9dfd259b27d8cde49da63b905afa200de4355a6abc1`。

| 组件 | 基线 |
| --- | --- |
| Rust 和 Cargo | 1.100.1，Windows x64 MSVC，edition 2024 |
| NSH 桌面库 | 精确锁定 0.11.0，关闭默认功能，启用 js、plot、svg、editor、rich-editor、webp |
| NSH TSX | CLI 内置打包器，类型检查使用 TypeScript 7.0.2 |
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
nsh build -o dist/native
nsh check
nsh test
nsh package --target web -o dist/web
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
将 `REEFLAT_SPACE` 设为空间绝对路径。
先将 `apps/ui/dist/native/assets` 复制到可执行文件旁。
保留 `assets` 目录名和内部结构。
执行 `cargo run --locked -p reeflat-desktop`。
同一空间只能有一个写入进程。
托盘图标可恢复窗口。关闭主窗会退出。
宿主不启用 NSH 更新器。

## Web 与无界面服务

执行 `cargo build --locked -p reeflat-server`。
按[服务部署说明](workbench.md)配置运行模式和密钥。
本机健康检查使用 `reeflat-server --healthcheck`。
请在可信局域网内通过 HTTP 访问 Docker 工作台。

## Android

安装 SDK 36、Build Tools 35.0.0 和指定 NDK。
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

Gradle 从默认 Cargo 输出目录复制动态库。
此流程仅构建调试包。
