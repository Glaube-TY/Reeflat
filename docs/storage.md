# 空间与离线数据

## 打开空间

空间以 `reeflat.json` 标识活动世代。
`database/format-workspace-1` 是空标志文件。
每个世代位于 `database/generations/<generation>/`。

| 数据库 | 用途 |
| --- | --- |
| core.sqlite | 空间配置、设备、插件授权 |
| state.sqlite | 业务记录、受管文件、同步队列与游标 |
| index.sqlite | 可重建索引 |
| runtime.sqlite | 本机作业、通知与运行状态 |

桌面进程独占空间。再次启动时请使用同一路径。
准入失败时请检查目录、占用和身份。
请勿手动切换世代或混合不同格式的文件。
保护副本和热快照用于本机恢复。
完整备份使用 `reeflat-backup` schema 1。
请另行保管密钥和经过验证的备份。

## 空间命令

执行 `cargo build --locked -p reeflat-sync --bin reeflat-space`。
命令的第二个参数必须是绝对路径。
Windows 默认使用当前用户的密钥保护。
其他环境需设置 `REEFLAT_SECRET_FILE`。
该文件包含 32 个随机字节。请放在空间外。

| 命令 | 行为 |
| --- | --- |
| `reeflat-space create <path>` | 显式创建新空间 |
| `reeflat-space open <path>` | 核对现有空间并返回身份 |
| `reeflat-space command <path>` | 从标准输入接收业务请求 |
| `reeflat-space export <path>` | 向标准输出写入 NDJSON |
| `reeflat-space diagnostics <path>` | 输出版本、格式和离线状态 |

调用业务命令时请指定 `REEFLAT_SETTINGS`。
它应指向空间外的独立配置目录。
CLI 拒绝平台控制命令和调用方指定的传输方式。
离线导出无需执行插件。末行提供 SHA-256 校验值。
