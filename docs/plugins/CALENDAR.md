# 日历

Windows 和 Docker 默认显示周视图，Android 右滑直达默认显示今天。视图选择包括日、周、月和含 12 个小月历的年视图。点日期、事项或更多数量可打开当天清单，按已选来源查看完整内容。来源菜单控制当前日历视图显示哪些来源。

自建日程保存在当前数据空间。任务插件发布计划和截止标记，笔记插件发布按新建时间排序的笔记标题。在任务组件的「日期与安排」修改计划时间。对接使用原任务插件的 `tasks/update`（仅传 `values.startAt`）、`tasks/outcome` 和 `tasks/forget-write`，其中未确认请求继续在任务插件按原请求核对。

日历随 Reeflat 构建。四种视图使用 MIT 许可的 [FullCalendar Standard](https://fullcalendar.io/pricing)，依赖许可随软件交付。
