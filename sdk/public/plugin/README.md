# 示例插件 · Sample Plugin

在集合 items 添加标题和整数。按 amount 排序或搜索标题。
summary 返回配置标签、条数与合计。日历按创建时间展示记录。
实体摘要只读标题。examples 数据集只公开标题和数值。
observe 接收另一提供方的 provider 标识。传 null 停止监听。

Add a title and an integer to items. Sort by amount or search titles.
The summary operation reads the configured label, row count and total.
Calendar entries use creation time. The entity summary reads the title.
The examples dataset exposes title and amount. Use observe with another
provider key to watch changes. Pass null to stop.

## 批量导入 · Import

每批最多 32 项，JSON 数组文本最多 7168 字节。示例文本如下。

```json
[{"amount":1,"title":"示例"}]
```

调用 import-start 并保留 jobId。用相同文本和返回的 offset 调用 import-next。
中断后先调用 import-resume。只从返回的 offset 继续。
完成后调用 import-clear。多批从尾部倒推哈希。

Keep the original jobId. Each chunk is JSON array text, up to 32 rows and 7168 bytes.
Compute hashes backwards with importChunkHash. The last nextHash is empty.
Pass jobId, chunk and nextHash to import-start. Pass the same values and the
returned offset to import-next. After interruption use import-resume first.
Continue at the returned offset. Use import-clear after completion.
