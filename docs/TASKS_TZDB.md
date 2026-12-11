# IANA 时区数据

当前生成输入为Python tzdata 2026.4 wheel，对应IANA 2026d。要求SHA-256：
c2169a8b0a7a5e9674da5a135ccdfb2b3e671b333ed9fed17b41f73c34476e81。

当前资源为 [tzdb-2026d.json](../plugins/tasks/src/tzdb-2026d.json)，消费者为 [timezone.ts](../plugins/tasks/src/timezone.ts)。可信UTC窗口为2020-01-01至2038-01-01，不表示任务或数据库的生命周期上限。

维护工具使用Python 3.11+标准库，先验证wheel再生成确定性JSON；支持离线wheel。运行参数以generate_iana_tzdb.py为准：

    python plugins/tasks/tool/generate_iana_tzdb.py --check

升级时同时核对IANA版本、上游hash、转换边界、间隙/重复时刻与消费者。正常构建和运行不下载wheel或执行Python；不得把生成检查当实际提醒、持久化或跨端验收。

时区源数据为公共领域事实；Python tzdata包装使用Apache-2.0，Reeflat不复制其Python实现到产品。上游：[IANA发布](https://www.iana.org/time-zones/releases/2026d)、[tzdata](https://github.com/python/tzdata/blob/master/LICENSE)。
