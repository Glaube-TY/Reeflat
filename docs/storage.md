# 空间与离线数据

应用与命令行共用 Rust 内核。
每个空间同时只允许一个写入进程。
使用系统文件锁。进程退出后锁会释放。
单独存在锁文件不会阻止重开。

## 打开空间

根目录的 `manifest.json` 指向活动世代。
`active.id` 选择 `generations` 下的目录。
文件名由该指针的四个字段给出。
`history` 按从新到旧的顺序列出检查点。

| 字段 | 职责 |
| --- | --- |
| meta | 空间和节点身份、世代历史、配置 |
| data | 不可变操作、属性、边、墓碑、冲突 |
| sync | 变更记录、待发布队列、游标、检查点 |
| local | 本机缓存、作业和恢复审计 |

连接开启 WAL、FULL 同步和外键。
打开前检查文件、身份、结构和完整性。
业务事务写入操作和待投递标记。
同步库按操作 ID 去重后才清除标记。
中断后再次打开即可续投。
连接 Hub 前请阅读[同步说明](sync.md)。
备份需同时包含清单、世代和 `objects` 目录。

首次打开同版单库工作台时，
内核只读导入阅读记录和画布布局。
原文件保留。后续打开使用世代清单。
请勿指向其他产品或旧版空间。

## 合并协议

`sparse-records@1` 以实体类型和实体 ID 分组。
`Space::edit` 从当前读取状态生成操作。
`Space::merge_ops` 提交一批操作。
同 ID 同内容重投有效。异内容会回滚整批。

- 单值属性以 `attr_key` 标识。
- 集合和关系另带稳定的 `element_id`。
  不同元素独立增删。同一元素按时钟裁决。
- 值为 JSON null 时仍可表示已写入。
  删除用 `deleted=true`。空属性名仅供删除实体。
  实体墓碑阻止旧字段复活。更晚的写入可重建。
- 全序字段依次为毫秒、逻辑计数、节点 ID、操作 ID。
  每个节点应按单调时钟产生编辑。
  `seen` 记录本属性已观察的各节点时钟。
  未观察到的分叉保留在 `Space::conflicts` 中。
  `resolve_conflict` 以新写入合并该属性的可见分支。
  原始操作留在历史中。
- 对象键按 Unicode 码点递增排列。
  精确数值用 `ExactDecimal` 和 JSON 字符串。
  普通 JSON 浮点数不承担精确金额语义。

## 检查点与恢复

先关闭持有空间锁的应用。
从仓库根目录构建工具。

```sh
cargo build --locked -p reeflat-core --bin reeflat-space
```

将可执行文件所在目录加入 PATH。
以下命令中的目录名由操作者指定。

```sh
reeflat-space checkpoint SPACE
reeflat-space export SPACE ARCHIVE
reeflat-space verify ARCHIVE
reeflat-space replay EMPTY_SPACE ARCHIVE
```

检查点命令复制四库并切换活动指针。
原世代保留为历史。检查点需要主动创建。
恢复时先隔离损坏世代，再复制最近健康世代。
隔离目录为 `quarantine/<世代 ID>`。
其中的 `evidence.json` 记录时间和文件摘要。
恢复到检查点会缺少之后的新写入。
请保留隔离目录以便进一步取证。

没有健康副本时，内核返回 `recovery_required`。
先备份整个空间并检查隔离目录。
仅在确认需要空白世代时执行
`reeflat-space rebuild SPACE --confirm-empty`。
本命令不会从受损文件找回记录。

## 导出与回放

导出目录必须尚不存在。
清单 `export-manifest.json` 说明字段与顺序。
每个 JSONL 文件都有行数和 SHA-256 摘要。
导出包括完整操作历史和当前投影。
其中可能包含已删除正文和冲突内容。
按敏感数据保管。校验和只检查一致性。
核实档案来源后再回放。

校验程序不需要原空间或插件。
它在内存中重放操作并逐份比对投影。
回放命令会合并到指定空间。
建议先回放到空目录再核对结果。
导出不包含插件程序、本机缓存或凭据配置。
