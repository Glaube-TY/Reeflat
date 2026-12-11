# QuickJS-NG WASI 资源

[运行时维护源码](../../runtime/quickjs/) 与 [Go 嵌入资源](../../kernel/runner/assets/) 使用同一受限执行契约。引擎更新时核对来源、摘要及交付许可证。

- 资源：fastschema/qjs v0.0.6 的 qjs.wasm，通过有校验和的Go模块代理获得。
- SHA-256：88fcbeead33cca3ec8394feb0fb3eec8047ec9ac5062aba7a63799cee11989b7；1,038,767 bytes。
- 引擎：quickjs-ng/quickjs，提交 d01ca4491fb24ccfeccb4c7394e28a3b21fd5986。
- 包装源：https://github.com/fastschema/qjs/tree/v0.0.6/qjswasm
- 引擎源：https://github.com/quickjs-ng/quickjs/tree/d01ca4491fb24ccfeccb4c7394e28a3b21fd5986
- MIT许可证：LICENSE.fastSchema、LICENSE.quickjs，发行时随实际引擎资源交付。

Host通过Wazero受限执行，不默认开放文件系统、环境、网络或Native对象。每次调用的时间、内存、并发和序列化预算以当前运行器实现为准，不能在封装层取消限制。

身份、SDK、取消、服务调度和卸载均通过统一的 Catalog 与 Broker。引擎维护同时验证资源摘要和插件在目标宿主中的运行行为。
