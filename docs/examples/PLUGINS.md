# 独立插件示例

text-tools和text-pipeline展示通过公开SDK构建独立插件。作者可以使用任意前端框架，交付最终静态资源和声明；宿主不预编译未知插件业务。

参考 [插件SDK](../PLUGIN_SDK.md) 和 [完整契约](../PLUGIN_SDK.md)。精确参数以各目录源码与pack.mjs为准。示例存在不代表真实宿主、隔离或跨端已通过。

两个示例都使用 `format: 1`。`minAppVersion` 随软件版本同步。请勿添加 `sdk`。动态插件可省略 `dataSchemaVersion`。默认值为 `1`。静态外观必须省略此字段。

## 两个示例

- [Text Tools](../../examples/plugins/text-tools/) 展示可以独立构建的静态前端与逻辑能力。使用宿主分配的安装身份、已选目录和公开 SDK。
- [Text Pipeline](../../examples/plugins/text-pipeline/) 展示通过公开 API 组合逻辑服务。跨插件调用沿用原请求身份、取消与结果核对。

从仓库外构建示例包，然后通过 Reeflat 的插件安装入口导入。检查空间信任、更新、卸载、数据保留和重开。
