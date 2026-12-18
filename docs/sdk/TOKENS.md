# CSS 变量与稳定部件

公共承诺按[稳定边界](STABILITY.md)分级；宿主主题可用的变量不等于会穿过独立 View 边界的变量。

[tokens.css](../../themes/kestrel-web/tokens.css) 是默认值的唯一来源；[theme.css](../../themes/kestrel-web/theme.css) 与各组件 CSS 是实际消费者。主题覆盖 CSS，无第二份 JSON token 格式。

## 层次与明暗模式

- 基础色板 `--rf-p-*` 为素石提供浅深壳层、纸面和岩蓝色样。浅色画布和纸面为 `#f2f3f5`、`#ffffff`，深色为 `#111317`、`#181b20`。
- 模式输入：`--rf-light-*`、`--rf-dark-*`，分别定义画布、表面、文字、边线、强调、主按钮、状态和选择颜色。
- 语义与组件：`--rf-canvas`、`--rf-text` 等语义色通过零特异性的 `:where()` 规则选择输入。按钮、输入框等控件引用语义色。作者在 `:root` 覆盖语义值可影响两种模式，也可分别覆盖模式输入。

安卓宿主用 `data-rf-mode` 表示生效模式（`light` 或 `dark`）。跟随系统时，安卓读取原生 `uiMode`。桌面端和浏览器保留 `system`，由 `prefers-color-scheme` 决定明暗。主题应优先匹配显式模式。插件通过 `--rf-color-scheme` 获取生效模式。该值也控制原生表单控件。样式基线为 Chromium 114。

```css
:root {
  --rf-light-accent: #184a65;
  --rf-dark-accent: #a1d5ed;
  --rf-type-font-family: "Segoe UI", "Noto Sans SC", sans-serif;
  --rf-type-font-size: 14px;
  --rf-border-width: 1px;
  --rf-border-style: solid;
  --rf-button-radius: 4px;
  --rf-input-radius: 4px;
  --rf-card-radius: 6px;
  --rf-card-shadow: none;
}
```

## 可定制元素

- 颜色：画布、表面及悬停/选中表面，主/次/弱文字，普通/弱/强边线，强调色、主按钮、成功/警告/错误/信息、选区、光标、滚动条、禁用状态。模式输入名称均与对应语义色同后缀。
- 排版：`--rf-type-font-family`、`--rf-type-code-font-family`、`--rf-type-font-size`，small/label/heading/title/display 字阶，regular/medium/strong 字重，正文与标题行高。派生字号随 14px 界面基准变化，强调字重为 600。Markdown 正文独立使用 15px。
- 通用尺寸：`--rf-space`、`--rf-radius`、`--rf-border-width`、`--rf-border-style`，控件三档高度、内边距、图标与图标按钮尺寸、焦点宽度/偏移/颜色、禁用透明度、过渡时长/曲线。
- 按钮：`--rf-button-*` 覆盖文字、背景、边线颜色/粗细/样式、圆角、阴影，普通悬停/按下/禁用及 primary 的各状态。
- 弱化文字操作：`--rf-text-button-text` 默认引用弱文字色，`--rf-text-button-hover-text` 引用次级色，`--rf-text-button-font-size` 引用 small 字阶；`--rf-text-button-min-height` 默认 24px，`--rf-text-button-padding` 默认半个间距单元上下/一个单元左右，`--rf-text-button-hover-decoration` 默认 underline。宿主和插件的列表续载共用 `data-rf-variant="text"`；无实底、边框或阴影，焦点与禁用继续采用通用变量。
- 表单：`--rf-input-*` 覆盖文字、占位符、背景、边线、圆角、阴影及悬停/焦点/禁用；`--rf-select-*` 单独覆盖下拉框；`--rf-toggle-accent` 控制勾选颜色。原生 checkbox/radio 的 `data-rf-size="sm"` 消费 `--rf-choice-size-sm`（默认 16px），标准尺寸仍为 18px；两者不改其他表单控件的尺寸。单选下拉使用 `--rf-select-indicator-size`（默认 10px）和次级文字色绘制细箭头，高对比模式显示浏览器原生箭头。`--rf-switch-track-bg`、`--rf-switch-thumb-bg` 和 `--rf-switch-thumb-shadow` 分别配置关闭轨道、滑块和滑块阴影。
- 卡片与工作台组件：`--rf-card-*` 定义背景、边线、圆角和阴影；`--rf-panel-*` 默认引用它，并提供独立覆盖、标题背景/文字/高度/字号。面板标题默认高 36px、字号 13px。桌面宿主以 `--rf-panel-gap` 为非铺满面板四边留出 4px，归一化布局尺寸继续按画布计算。铺满组件保持零外边距、零边线与零圆角。
- 工作台编辑：`--rf-layout-accent` 控制选框、控制点和尺寸反馈主色；`--rf-layout-mask-bg` 控制内容遮罩；`--rf-layout-handle-bg` 控制控制点背景；`--rf-layout-handle-hit-size` 默认 30px；`--rf-layout-border-dash` 默认 `4 3`。操作栏与尺寸编辑复用 menu、surface、text、danger、selection 和 motion 语义变量，不随参考示例固定蓝色或浅色场景。
- 导航与列表：`--rf-workspace-sidebar-width`、`--rf-sidebar-*`、`--rf-tabs-bg`、`--rf-tab-*`、`--rf-row-*`，控制侧栏、选中项、标签页指示线与列表状态。宿主侧栏选中项复用 `--rf-sidebar-selected-bg` 与 `--rf-sidebar-selected-shadow`，标签页使用透明选中表面和 2px 指示线。
- 设置窗口：`--rf-settings-width`、`--rf-settings-height`、`--rf-settings-nav-width` 和 `--rf-settings-row-height` 控制默认宽、高、内部分类宽度及 52px 设置行最小高度；视口限制、窄窗口切换与表单对齐由平台布局负责。
- 移动设置：`--rf-mobile-settings-width`（默认 480px）约束列表和选择弹窗；`--rf-mobile-settings-icon-size`（默认 16px）用于行内图标和紧凑页头。行高与返回目标复用 `--rf-mobile-page-control-size`，列表颜色和反馈沿用通用语义变量。
- 底部弹层与任务：`--rf-dialog-sheet-height`（默认 72dvh）限制底部弹窗高度，`--rf-task-compact-body-height`（默认 72px）控制窄任务详情的正文最小高度；宽容器继续使用 `--rf-task-body-height`。
- 输入补全：`--rf-completion-width`（320px）、`--rf-completion-max-height`（288px）；候选列表复用 menu/row/text 语义颜色、字体、边线与圆角，窄屏和视口边缘由编辑器约束。
- 优先级与日期：`--rf-priority-high/medium/low` 默认使用红/黄/蓝；中优先级取参考图的明黄色，独立于品牌强调色，在明暗模式下保持相同标识色。`--rf-priority-medium-mark` 单独提供黄色底上的深色勾号，不通过压暗黄色来适配文字；`data-rf-priority` 让旗标和原生复选/单选框消费同一颜色；无优先级引用弱文字色。`--rf-priority-stroke-width` 默认数值 2，用于优先级复选框描边（像素）与 SVG 线宽；`--rf-priority-flag-fill` 默认 currentColor，有优先级填充旗面，无优先级保持空心。`--rf-due-color` 默认引用高优先级红色，由业务仅对未完成且当天到期/已逾期的截止时间添加 `data-rf-due`，计划时间和已完成状态不冒充逾期。
- 色卡：`--rf-color-palette` 为最多 16 个空格分隔的 `#rrggbb`，默认提供 8 色。共享 ColorPicker 与 `data-rf-ui="color-palette|color-swatch"` 复用通用控件尺寸、焦点及边框；选中的色值经调用方原业务接口保存，调色板和主题切换不自动改写已有标签颜色。
- 浮层与标签：`--rf-menu-*`、`--rf-dialog-*`、`--rf-tag-*`，覆盖背景、文字、边线、圆角、阴影、菜单项高度及遮罩。浮层外圆角为 10px，控件内圆角为 6px。`--rf-dialog-backdrop` 提供模态弹窗的半透明暗幕，默认浅色 28%、深色 56%，内置主题按色温覆盖。标签 `data-rf-size="sm"` 使用 `--rf-tag-compact-padding`（默认上下 0、左右 1.5 个间距）及 `--rf-tag-compact-font-size`（默认正文基准的 0.8 倍），由业务按角色选择，不硬编码另一套样式。
- Markdown：`--rf-editor-*` 控制正文/代码字号与行高、背景/文字、工具栏、当前行、光标定位块、代码块、引用线、表格及共享滚动条。代码字体沿用通用等宽字体。`--rf-editor-reading-width` 默认 780px，用于完整版单栏正文的阅读行宽。完整 Markdown 编辑器在窄容器通过 `--rf-editor-narrow-scale`（默认 0.9）按同一比例缩放正文、代码和 H1–H6；笔记文档名也消费同一变量。字阶仍引用原主题的 display/title/heading/body/label/small，实时预览、编辑中标题和预览模式保持相同层级。
- 工作台编辑操作：`--rf-picker-size` 定义添加入口的最小高度（默认 36px），`--rf-picker-icon-size` 定义拼图图标尺寸（默认 20px）。添加组件使用平台主按钮。完成编辑和其它布局操作共用工作台底部的浮层样式，选择组件复用通用 Popover。

已有 `--rf-surface-muted`、`--rf-accent-contrast`、`--rf-color-primary/background/foreground` 继续作为共享别名。结构尺寸和部件选择器以实际 CSS 为准；装饰变量不改变布局身份、权限或存储位置。

例如主题可以只改变文字操作，不影响普通按钮：

```css
:root {
  --rf-text-button-text: var(--rf-text-secondary);
  --rf-text-button-hover-text: var(--rf-accent);
  --rf-text-button-font-size: var(--rf-type-size-label);
  --rf-text-button-padding: 2px 6px;
  --rf-text-button-min-height: 28px;
  --rf-text-button-hover-decoration: underline;
}
```

任务组件使用 --rf-tasks-sidebar-width（默认复用笔记侧栏宽度）、--rf-task-detail-width（600px 详情栏最大宽度）、--rf-task-body-height（340px 任务正文编辑高度）和 --rf-task-row-height（36px 最小行高）；复选框沿用 checklist 的大小与完成删除线变量。颜色、输入、行悬停、选中和文字按钮仍复用公共语义变量，不另建任务配色。

## 通用 HTML 与组合部件

[sdk/plugin/ui.css](../../sdk/plugin/ui.css) 是宿主和插件按需复用的样式实现，导出为 `@reeflat/plugin/ui.css`；标记与用例见 [通用界面样式](UI.md)。提供按钮变体/尺寸、完整原生表单、选择与开关/滑块、表格、导航、状态及浮层，不为此增加业务插件或设置页面。

扩展变量包括 `--rf-on-accent`、`--rf-button-danger-text`、`--rf-input-invalid-border`，choice/switch/range/table/tooltip/popover/avatar/progress/spinner/skeleton/alert/kbd 系列，dialog/drawer/toast 尺寸、分隔线与树缩进。它们继续引用现有色板、语义色、4px 间距与字体；局部状态派生值不扩充全局色板。

样式和行为是不同边界：标准 HTML 复用原生键盘、焦点和表单行为；自定义 tabs/menu/tooltip 等 ARIA 交互由插件所选框架承担。系统原生选择器内部样式不属于 CSS 契约。新增变量继续接受512 项/12KiB 字典和 16KiB View 帧门禁，不提高传输上限。

## 插件和弹窗

可信内置组件消费同一套变量。独立 Web View 接收当前语义/组件变量，作者按需使用 `connectView().onState` 与 `applyTheme(theme)`，不注入宿主布局 CSS。`applyTheme` 同时应用 `color-scheme`，撤去变量时恢复先前内联值，保留作者后续自己改写的值。平台业务弹窗使用相同快照并支持实时更新，不为换色重建表单。

快照排除基础色板、明暗输入及宿主专用的 `--rf-mobile-*` 和 `--rf-titlebar-*`，只包含当前模式的语义与组件值。普通颜色及阴影中的 `light-dark()` 色值只发送当前分支，其它 CSS 表达式继续保留。最多 512 项，单项名称 64 字符、值 512 UTF-8 字节，整个变量字典 12 KiB，View 帧仍为 16 KiB。宿主先尝试关键变量，再遍历其余白名单。空值略过；单项无效、超过单项或剩余字典预算时，跳过整项并将这次采样记为 `limited`，继续尝试后续能装入的项。不会截断字符串，也不因一项过大而拒绝整份快照。`limited` 是宿主的部分外观提示，不是插件收到的变量或权限标志。没有额外数据或系统能力随主题暴露。

Windows 宿主标题栏使用内置 Reeflat 标志及 SDK 图标；以下变量只服务宿主，不发送给独立 View：

- 几何与字阶：`--rf-titlebar-height`、`--rf-titlebar-button-width`、`--rf-titlebar-logo-size`、`--rf-titlebar-icon-size`、`--rf-titlebar-icon-stroke-width`、`--rf-titlebar-font-size`。
- 表面、文字及按钮状态：`--rf-titlebar-bg`、`--rf-titlebar-text`、`--rf-titlebar-inactive-text`、`--rf-titlebar-border`、`--rf-titlebar-hover-bg`、`--rf-titlebar-active-bg`、`--rf-titlebar-close-bg`、`--rf-titlebar-close-text`。

默认值只在 tokens.css。标题栏默认高 34px，图标描边 1.25。`--rf-light-titlebar-bg` 与 `--rf-dark-titlebar-bg` 默认引用相应画布底色，主题可以单独覆盖。其他文字/按钮状态复用相应语义色，动态覆盖不重挂内容。稳定部件为 window-titlebar、window-brand、window-controls；拖拽区和三个窗口动作由宿主维护，主题不改变其权限或关闭保护。全屏时收起，浏览器/移动端不伪造窗口控件，原快照预算保持。

操作系统窗口边框、原生文件选择器及媒体/二维码内容不受网页 CSS 变量控制。第三方插件自行决定其内部布局与适配程度。

## 内置主题

素石 `reeflat-default` 是唯一的内置主题，使用宿主默认变量，支持浅色、深色和跟随系统。第三方主题通过安装包的 `appearance.entry` 提供 CSS，工作台与独立 View 沿用统一外观链路应用样式。

## 维护与验证

新增变量或改名时检查实际消费者、SDK 类型及明暗模式。资源沿用统一安装机制。保留焦点、错误状态、对比度、缩放和 reduced-motion。验证主题安装、热切换、卸载与冷开。

图标使用 `--rf-icon-size`（默认18px）、`--rf-icon-color`（默认inherit）与 `--rf-icon-stroke-width`（默认1.25）；颜色随按钮/文字状态继承。粗细按24×24画布定义，未启用 non-scaling stroke。商标为填充路径，主题自带图标的描边由其SVG源码控制。稳定名称及调用见 [图标 SDK](UI.md#统一图标)。

图标列表使用 `--rf-resource-icon-size`（默认48px）作为中等图标基准；小/大图标按2/3和4/3缩放，网格宽高与间距从它和既有字体/间距变量派生。系统位图按实际 CSS 尺寸与设备像素比请求。扩展卡片使用 `--rf-extension-icon-box-size`（40px）与 `--rf-extension-icon-size`（22px），位图在图标框内按比例缩放。

## 可调侧栏与文档图标

笔记的大纲页与文档树/标签共用 `--rf-notes-sidebar-width`；独立 Markdown 大纲使用自己的宽度变量。日记月历侧栏使用 --rf-journal-sidebar-width，默认 308px。侧栏默认宽度为 `--rf-workspace-sidebar-width`（192px）、`--rf-notes-sidebar-width`（208px）、`--rf-markdown-outline-sidebar-width`（192px）、`--rf-settings-nav-width`（168px）；用户调整后的设备偏好覆盖默认值，窄容器限制最大占比。共用分隔条消费 `--rf-sidebar-resize-size`（8px）、`--rf-sidebar-resize-color` 和 `--rf-sidebar-resize-active-color`，颜色引用边线/强调语义。笔记树消费 `--rf-note-tree-row-height`（30px）、`--rf-note-tree-indent`（12px）、`--rf-note-disclosure-width`（16px），不在业务文件重复固定值。

共用图标使用 `--rf-document-icon-size`（16px）和 `--rf-document-icon-hit-size`（24px）；标题可局部按展示字阶放大。选择器使用 `--rf-emoji-size`（28px）、`--rf-icon-picker-width`（360px）、`--rf-icon-picker-grid-height`（288px）、`--rf-icon-picker-cell-size`（36px），并受当前视口约束；表面、文字、悬停、焦点、输入和弹窗继续消费通用变量。选择器续载使用 text 文字变体。主题仅改变外观，不改变图标值或保存协议。

Markdown 待办共用 `--rf-checklist-marker-size`（.95em）、`--rf-checklist-marker-width`（1.4em）、`--rf-checklist-marker-gap`（.3em）、`--rf-checklist-marker-offset`（-.03em）及 `--rf-checklist-completed-decoration`（line-through）。标记区高为当前首行 1lh，复选框较正文略小，轻微偏移用于视觉居中，换行后仍贴齐第一行。颜色、边框、勾号、焦点和禁用继续复用原 choice/toggle 变量；不缩小全局表单控件。稳定部件为 checklist-row/marker/text，完成样式同时用于源码文本；主题只改变外观，完成状态仍来自 Markdown。

## 移动导航

宿主手机外壳和 SDK 控件消费 --rf-mobile-nav-*：height、compact-height、bg、text、active-text、active-bg、font-size、icon-size、item-min-width、item-radius；整页导航使用 --rf-mobile-page-duration、easing、header-height、control-size。默认值只在 tokens.css 中定义；compact-height 默认引用 mobile-page-control-size，简洁模式通过 SDK 的 data-rf-mode="icons" 选择，详细模式为 labels。底部预留系统安全区域，“更多”保持固定，组件自己管理正文与页头。mobile 与 titlebar 都是宿主变量。

## 独立视图主题

[公开变量清单](../../sdk/theme/view-tokens.json)记录跨隔离边界提供给独立 View 的名称，默认值仍由 `tokens.css` 定义。宿主读取这些变量的当前生效值，在首个可见独立 View 需要时生成快照。同一数据空间和外观版本共用快照，隐藏 View 在重新显示时更新。快照优先尝试 `--rf-color-scheme`、`--rf-canvas`、`--rf-surface`、`--rf-text`、`--rf-border`、`--rf-accent`、`--rf-type-font-family`、`--rf-type-font-size`。其余候选按白名单读取；超限项整体略过并在宿主标记 `limited`，后续仍可加入较小项。图标配置独立随桥接消息发送。变量名和语义是契约，默认色值和序列化顺序不是。日记等内置组件的专用布局变量由页面样式继承。主题继续通过公开名称覆盖颜色、排版和通用控件外观。

独立 View 的快照上限为 12 KiB（UTF-8 JSON），整个桥接消息上限为 16 KiB。增加共享变量时，验证默认浅色和深色主题的快照体积，并核对已有插件通过 `applyTheme` 获得的值。
