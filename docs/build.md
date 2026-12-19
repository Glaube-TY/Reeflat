# 0.0.1 构建基线

## 工具链

使用 [NSH v0.10.1 官方发布包](https://github.com/longbridge/nsh/releases/tag/v0.10.1)。
源提交为 `b799cb02bf7b01ffec81b2d2df6b42fee56f9b74`。
解压前核对 SHA-256。

| 发布文件 | SHA-256 |
| --- | --- |
| nsh-windows-x86_64.zip | `85f8fd4be215834b92863a0fe882bab6fd4a35873017730331e6d3f253d0b896` |
| nsh-web.tar.gz | `e116f1238110b28cc9418fbd09a467998222819ac1ed259925b755b9c8b9c79f` |
| nsh-embed-android.zip | `0ca6a19943dd2a2bbde5deb31962554875a0c6e41e157e8a350dc4931d68b888` |

将 Windows 和 Web 包解压到同一目录。
把其中的 `nsh/bin` 加入当前终端的 PATH。
`nsh --version` 应显示 `0.10.1 (b799cb0)`。
Android 使用发行版 `nsh-embed-android/nsh.aar`。
将其绝对路径赋给 `NSH_AAR`。
该文件的 SHA-256 为
`f1a69c0d214d829f7fd82abb95005749d04d8aa16dd5064d316915dba4555e95`。

| 组件 | 基线 |
| --- | --- |
| Rust 和 Cargo | 1.100.1，Windows x64 MSVC，edition 2024 |
| NSH 桌面库 | 精确锁定 0.10.1，关闭默认功能，启用 js、plot、svg、editor |
| NSH TSX | CLI 内置打包器，类型检查使用 TypeScript 7.0.2 |
| Node | 24.18.0 可选，应用运行无需 Node |
| Android | JDK 17、Gradle 8.14、AGP 8.13.0、NDK 28.2.13676358 |
| Android 平台 | minSdk 26、compileSdk 和 targetSdk 36、arm64-v8a |

## 共享工作台

从仓库根目录执行。
桌面编译前必须先生成原生包。
每次修改 TSX 后都要重新生成。

```sh
cd apps/ui
nsh build -o dist/native
nsh check
nsh test
nsh package --target web -o dist/web
cd ../..
cargo fmt --check
cargo test --workspace --locked
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

两端使用同一份原生包。
Windows 嵌入 `bundle.js` 和权限清单。
Android 打包 `bundle.nshc` 和权限清单。
主视图按权限清单调用宿主。
[外部插件](workbench.md)使用独立的权限上限。
语义名称在 `apps/ui/icons/catalog.json` 中定义。
每个名称对应同目录的同名 SVG。

## Windows

将 `REEFLAT_SPACE` 设为新空间路径。
先将 `apps/ui/dist/native/assets` 复制到可执行文件旁。
保留 `assets` 目录名和内部结构。
执行 `cargo run --locked -p reeflat-desktop`。
同一空间只能有一个写入进程。
托盘图标可恢复窗口。关闭主窗会退出。
附加 `-- --smoke` 可检查首个读取请求。
此模式在短暂展示后自动退出。
宿主不启用 NSH 更新功能或安装器。

## Web 与无界面服务

执行 `cargo build --locked -p reeflat-server`。
服务无需图形运行时。
启动前单独设置以下环境变量。

| 变量 | 内容 |
| --- | --- |
| `REEFLAT_WEB` | 指向 `apps/ui/dist/web/Reeflat` |
| `REEFLAT_SPACE` | 独占空间路径。须与静态目录分离 |
| `REEFLAT_TOKEN` | 至少 24 个可见 ASCII 字符的随机令牌 |
| `REEFLAT_BIND` | 可选，默认 `127.0.0.1:8080` |

执行 `cargo run --locked -p reeflat-server`。
浏览器访问监听地址，输入令牌并连接。
`GET /health` 公开返回版本号。
`POST /api/reading` 接受 `record` 和 `week`。
`GET /api/events` 发送 SSE 刷新事件。
`POST /api/workbench` 处理表格和画布。
`GET /api/extension` 返回验签脚本和汇总。
所有 `/api` 接口均要求 Bearer 令牌。
写入时复用记录 ID 可安全重试。
同 ID 不同内容返回冲突。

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
