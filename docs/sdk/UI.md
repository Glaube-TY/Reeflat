# 通用界面与浮层 SDK

`@reeflat/plugin/ui.css` 是可选的纯 CSS 界面库，与框架无关。宿主和内置插件已经使用同一文件；独立 Web View 自主选择是否引入。默认值来自 [tokens.css](../../themes/kestrel-web/tokens.css)，不在样式库中复制色板。

## 接入

作者在构建入口导入样式，并复用当前 browser SDK：

```js
import '@reeflat/plugin/ui.css';
import {connectView,applyTheme} from '@reeflat/plugin/browser';

const view=connectView();
view.onState(state=>applyTheme(state.theme));
```

把构建后的 CSS、JS 及资源加入清单并封包。无打包器时，可将 SDK 的 ui.css 作为本地资源随包提供，再用 `<link rel="stylesheet" href="ui.css">` 引用；内部相对引用的 SDK JS 资源也须随包声明。宿主不会替第三方注入样式，也不因使用此文件增加文件、数据库或系统权限。

原生 HTML 获得统一基线，复合部件通过 `data-rf-ui` 明确采用布局。类名、内部框架及业务状态仍由作者控制。

## 已提供的元素

- 排版：h1–h6、正文、链接、强调、辅助文字、行内代码、代码块、键盘键、标记、引用、定义列表、分隔线、图片/视频及图注。
- 按钮：默认、主要、危险、轻量、链接、弱化文字、图标；小/标准/大尺寸；悬停、按下、焦点、禁用、忙碌状态；原生 button 与 input 的 button/submit/reset 类型。
- 表单：文本、搜索、密码、邮箱、数字、日期/时间、颜色、文件、文本域、单选/多选下拉、选项组、复选/部分选择、单选框、开关、滑块、fieldset/legend、标签、帮助/错误、输入组合；只读、禁用、必填和校验状态。
- 导航：工具行、标签页、分段选择、面包屑、分页、普通列表、原生 details 嵌套树形列表、折叠区。
- 展示：卡片及头/内容/尾、表格/表头/条纹/选中/悬停/数字对齐/溢出容器、徽标、可关闭标签、图片或首字头像。
- 反馈：信息/成功/警告/错误提示、Toast/通知栈、进度条/不确定进度、meter、加载指示、骨架、空/错误状态、屏幕阅读器文本。
- 浮层：菜单、Popover、Tooltip 外观、原生 Dialog、侧边 Drawer、遮罩、焦点边界。
- 浏览器状态：文字选区、光标、占位符、滚动条、减少动态效果、高对比模式下回退原生选择控件。

## 标记与变量

基础控件优先使用对应的 HTML 元素，不用 div 模拟按钮或输入框。按钮悬停反馈只在支持悬停的设备上生效；触摸按下与键盘焦点保持各自的反馈。文本输入框、文本域和下拉框聚焦时用 `--rf-input-focus-border` 加强原边界，使用软表面的搜索框同时恢复输入底色。按钮、复选框和开关保留键盘焦点轮廓。单选下拉在普通模式使用主题细箭头，高对比模式使用原生箭头。

```html
<button data-rf-variant="primary">保存</button>
<button data-rf-variant="danger" disabled>删除</button>
<button type="button" data-rf-variant="text">加载更多</button>
<button data-rf-variant="ghost" data-rf-size="icon" aria-label="关闭">
  <svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6"><path d="M6 6l12 12M6 18L18 6"/></svg>
</button>

<div data-rf-ui="field">
  <label for="title">标题</label>
  <input id="title" required aria-describedby="title-help">
  <p id="title-help" data-rf-ui="help">请输入文档标题。</p>
</div>

<label data-rf-ui="check-label">
  <input type="checkbox" role="switch">启用提醒
</label>

<div data-rf-ui="alert" data-rf-tone="success" role="status">已保存。</div>
<span data-rf-ui="badge" data-rf-tone="warning">待处理</span>
<progress value="3" max="10" aria-label="导出进度">3/10</progress>
```

- `data-rf-variant`：`primary`、`danger`、`ghost`、`link`、`text`；不填为普通按钮。`data-rf-ui="disclosure"` 也支持 `text`，将低频管理操作呈现为弱层级文字入口，保留原生三角、展开状态和键盘行为，消费同一组 `--rf-text-button-*` 变量。
- `data-rf-size`：按钮与普通表单控件支持 `sm`、`lg`，按钮另支持 `icon`；原生 checkbox/radio 的 `sm` 消费 --rf-choice-size-sm，不改变命中后的原生行为；标签与徽标的 `sm` 消费 --rf-tag-compact-padding 与 --rf-tag-compact-font-size。不填为标准尺寸。
- `data-rf-tone`：`info`、`success`、`warning`、`danger`，徽标/标签/提示/Toast/进度共用现有明暗语义色。
- 分类标签可设置 `data-rf-ui="tag" data-rf-color`，并以 `--rf-tag-color` 注入已有分类色；SDK 按 `--rf-tag-tint` 与 `--rf-tag-colored-*` 主题变量生成淡色胶囊，始终保留名称，不把分类色混作告警语义色。
- `data-rf-ui`：`button`、`field`、`check-label`、`help`、`error`、`input-group`、`toolbar`、`card`、`card-body`、`prose`、`media`、`divider`、`table-scroll`、`tabs`、`segmented`、`breadcrumbs`、`pagination`、`disclosure`、`list`、`tree`、`badge`、`tag`、`color-palette`、`color-swatch`、`avatar`、`alert`、`toast`、`toasts`、`empty`、`spinner`、`skeleton`、`sr-only`、`menu`、`popover`、`tooltip`、`dialog`、`drawer`、`dialog-body`。
- 表格可设置 `data-rf-striped`、行 `aria-selected="true"`、表头 `aria-sort` 及单元格 `data-rf-align="end"`；宽表格外包 `data-rf-ui="table-scroll"`。

列表底部续载统一使用 `data-rf-variant="text"`：按文字宽度显示、小号弱色、透明无边框，悬停/按下加深并加下划线。原生 button 保留 Enter/空格、禁用和键盘焦点；异步读取继续设置 disabled/aria-busy，样式不改变分页请求。颜色、字号、最小点击高度、内边距及悬停装饰使用 [主题 SDK](TOKENS.md) 的 `--rf-text-button-*`，内置与后续插件不得另画大按钮。

主题沿用原有按钮、输入、卡片、菜单、字体及状态变量，并提供 choice/switch/range/table/tooltip/popover/avatar/progress/alert/spinner/skeleton/kbd 等组件变量。名称与默认值以 [tokens.css](../../themes/kestrel-web/tokens.css) 为准，分层和传输边界见 [主题变量](TOKENS.md)。`--rf-ui-tone-*`、`--rf-priority-color` 与 `--rf-swatch-color` 是元素内部派生或传入的值，不是第二份全局色板。

优先级使用 data-rf-priority="high|medium|low|none"，旗标与原生 checkbox/radio 共用 --rf-priority-high/medium/low；none 沿用弱文字色。优先级标识独立于品牌强调色；中优先级使用明黄色，在明暗模式下不压成棕色。其勾号使用 --rf-priority-medium-mark，说明文字可通过 data-rf-part="priority-label" 使用表面前景色，颜色和文字可读性分别处理。--rf-priority-stroke-width 以数值统一复选框的像素描边与 SVG 描边；有优先级的旗标使用 --rf-priority-flag-fill，默认实心，无优先级保留空心。到期状态由业务判断，再以 data-rf-due="today|overdue" 消费 --rf-due-color；颜色不能代替日期、名称和优先级选项文字。

内置组件共用 `packages/ui/src/color-react` 中的 ColorPicker，传入 label、value、onChange、disabled 与 locale。它复用平台 DialogTrigger、原生 radio 和自定义颜色输入，提供色卡、自定义与无颜色；调用方用既有业务 API 自动保存，不自建弹窗或第二份颜色数据。--rf-color-palette 是空格分隔的六位十六进制色值，最多显示 16 个不同颜色，默认 8 色仅定义在主题；打开期间主题变化会动态更新。框架无关界面可组合 data-rf-ui="color-palette|color-swatch" 与 --rf-swatch-color 使用相同外观。

## 扩展卡片

宿主的插件、主题和图标复用 data-rf-ui="card" 与 extension-grid/card/copy/summary/icon/status/controls/detail/detail-body/facts/description 部件。卡片主体是平台 DialogTrigger，快捷按钮和开关是独立的同级控件；详情继续使用同一个全局浮层栈。外观复用 card、row-hover、text、type、space、resource-icon-size 等既有主题变量，不新增色板或窗口体系。窄容器自动单列，简介只截断展示，不修改完整描述。

## 共享 Markdown 编辑器

共享 Editor 只有同一套引擎。profile 是默认配置：full 提供完整笔记工具、大纲、字数和双栏；compact 默认实时预览及基础工具；input 默认源码输入且无工具栏。场景差异通过公开 MarkdownEditorOptions 组合，不按业务新增编辑器或不断增加档位，也不在业务 CSS 隐藏底层工具。

React Editor 的 options.mode 可固定 source/live/preview/split，指定后不提供模式切换；options.placeholder 为最多 512 UTF-16 单元的空内容提示，由共享 CodeMirror 占位扩展显示，输入后消失且不写入 Markdown；options.toolbar=false 移除格式栏、格式快捷键、斜杠命令和表格/图片编辑菜单，仍保留 Markdown 输入、撤销、实时渲染及已有资源解析。未传参数时保持 profile 的原行为；大正文继续遵循共享预览预算，超限显示源码以保护输入。配置变化复用原 CodeMirror 实例、历史和保存回调，不改变数据格式、只读权限、IME、Unknown 或受保护草稿。

full 的撤销／重做和模式切换属于文档操作区，位于格式工具栏之外；React Editor 的 modeTarget 承载这一操作组，未传入时由共享编辑器显示在顶部。撤销／重做沿用同一个 CodeMirror 历史及只读、预览和 IME 保护。窄容器的 full 格式工具栏为无滚动条的单行横向滚动，操作区和编辑器实例不随尺寸切换重建。

任务选择 compact 并传 options={{mode:'live',toolbar:false}}，正文只用 Markdown 语法编辑；笔记沿用 full。受保护表单的 Markdown 字段、声明式 editor/markdown 视图通过 editorProfile 与 editorOptions 传递同一类型；平台严格校验参数，通过既有统一弹窗操作及 Broker 供 SDK、HTTP/MCP/CLI 使用，不另建业务路由。

此组合方式参考[思源官方 Protyle 参数声明](https://github.com/siyuan-note/petal/blob/main/types/protyle.d.ts)中的 mode、toolbar 和 render；仅借鉴参数组织，继续使用 Reeflat 的编辑引擎、权限和保存机制。

## 统一浮层与通知

`@reeflat/plugin/ui` 提供与框架无关的 DOM API；样式继续按需引入 `@reeflat/plugin/ui.css`。宿主、内置组件和共享编辑器使用同一实现。每个 Document 共用一个栈，分别打包或重复导入不会产生第二个层级管理器。

- `openDialog(content, options)`：把模块持有的 HTMLElement 放进通用容器，返回带 `close()` 的句柄。`anchor`、`anchor-side` 和 `cursor` 使用紧凑的非模态顶层浮层。居中对话框与底部 Sheet 保留暗幕和模态焦点。标题、表单与按钮由模块提供。
- `registerLayer(element, options)`：已有 Dialog/Popover/菜单接入相同栈，返回 `dismiss()`、`reposition()` 与 `dispose()`。调用方用 `onDismiss` 隐藏内容，`dispose` 只释放容器管理；React 可在关闭时保留内容挂载。
- `bindPopover(element, options)`：将现有原生 popover 的开关接入统一管理，返回清理函数，保留原触发方式。
- `confirm(options)`：复用同一容器，确认返回 true，取消、外部点击或 Esc 返回 false；`tone:'danger'` 用于危险操作。
- `notify(message, options)`：独立右上角通知，返回 `update()` 与 `close()`。info/success/warning/error/progress 共用一个通知区，不加入弹窗栈。默认四秒，error/progress 默认常驻，duration:0 可明确常驻；悬停或键盘焦点暂停计时。相同 key 更新原通知，最多三条可见、总量三十二条。

React DialogTrigger 的 options.initialFocus 可以指定可见内容中的初始焦点。位置 `position` 支持 center、cursor、anchor、anchor-side、bottom、top-left、top-right、bottom-left、bottom-right。anchor-side 优先放在参考位置旁边，靠近边缘时自动换边。鼠标位置用 `point:{x,y}`，锚点用 `anchor:HTMLElement`，坐标为当前视口 CSS 像素。`width/height` 接受像素数或 CSS 长度。`initialFocus/returnFocus` 控制初始焦点和关闭后的焦点。精确类型见 [ui.d.ts](../../sdk/plugin/ui.d.ts)。

浮层统一避开可见的桌面标题栏。SDK 按可见视口提供 `--rf-layer-available-width` 和 `--rf-layer-available-height`。普通居中弹窗最高为 `--rf-dialog-max-height`（默认 600px），并受 80dvh 与可用高度约束。可滚动内容使用 `data-rf-ui="dialog-body"`。设置和受保护窗口沿用各自尺寸与同一视口边界。软键盘收缩可见视口时，模态弹窗随之重排。`bottom` Sheet 贴齐可见视口底部，保留安全区和退出时的模态边界。

业务模块只提供内容和触发入口，不能自行实现弹窗开关、关闭监听、层级或显隐状态。内置 React 内容使用平台的 `sdk/plugin/dialog-react.tsx` 适配器声明触发器与内容；适配器只调用上述现有 DOM API，不另建层级管理器。普通设置编辑后自动保存并生效，内容中不添加保存、确认、取消、关闭按钮或叉号；错误恢复控件仅在实际失败时出现。适配器可选 onActivate 只用于刷新内容，command 只标识统一命令触发入口，均不交由业务管理浮层开关。共享 ContextMenu 的 search 为可访问的搜索框名称，MenuAction.keywords 补充检索词；方向键/Enter 与 IME 防误执行在 SDK 统一处理。

React 内容用 `useHoverPreview({visible, selector, identify, render})` 接入。把返回的 `scope` 和 `triggers` 应用到触发区域，并在区域旁渲染 `layer`。selector 可匹配原生按钮、链接或动态生成的标记。identify 只返回当前目标的 id、标题及所需输入，render 在打开后挂载内容，可用 protect 注册异步关闭保护。摘要列表的 renderPreview 同样接入此适配器。

浮层使用同一全局栈。鼠标悬停约 300 毫秒后打开，可移入内容并操作。移出触发项和浮层后收起，跨触发区域切换时先关闭原预览。视口边缘自动换边，长内容内部滚动。键盘聚焦触发项后可用 Alt+↓ 进入，Esc 先关闭最上层。鼠标移出后的关闭不受点击焦点阻挡，等待保存时重新核对鼠标位置，未确认输入保留在原浮层。悬停内容的可移入与可关闭规则见 [W3C 悬停或聚焦内容](https://www.w3.org/WAI/WCAG22/Understanding/content-on-hover-or-focus.html)。

普通弹窗外部一次按下并释放只关闭最上层，不点击穿透；从内部拖到外部或明显拖动不会关闭。弹窗 Esc 每次只关闭一层，长按和组合输入不连关。`closeOnOutside/closeOnEscape` 可关闭默认行为；`beforeClose` 可异步保存草稿或返回 false 拒绝关闭，失败保留窗口及输入。SDK 不自动提交业务数据；普通 DOM 内容由模块继续持有，受保护表单保留原 CAS、回执、Unknown 和恢复处理。

```js
import '@reeflat/plugin/ui.css';
import {openDialog, confirm, notify} from '@reeflat/plugin/ui';

const content=document.createElement('section');
const input=document.createElement('input');
input.setAttribute('aria-label','名称');
content.append(input);
const dialog=openDialog(content,{label:'功能设置',width:640,initialFocus:input});
// 关闭后仍可用同一 content 再次打开，输入节点不会重建。

const accepted=await confirm({label:'删除项目',message:'确定删除这个项目？',tone:'danger'});
const notice=notify(accepted?'已确认':'已取消',{key:'action',duration:4000});
notice.update('操作完成',{tone:'success'});
```

独立插件的全局通知走所属工作台桥，不取得宿主 DOM 或任意 surface：

```js
import {connectView} from '@reeflat/plugin/browser';
const view=connectView();
const notice=await view.notifications.show('正在导出',{key:'export',tone:'progress'});
await notice.update('导出完成',{tone:'success',duration:4000});
// 必要时 await notice.close();
```

独立插件自己的 DOM 浮层只覆盖自己的 Document。需要工作台级表单、编辑器或确认时，复用 SDK 根入口已有的 `openDialog(prompt, resultOperation, context, completionOperation?)`，由平台在所属工作台容器展示；不要与 DOM 模块的同名函数混淆。可信宿主绑定表单身份，读取/编辑/提交/ack 沿用既有受保护会话。通知桥按当前 View 身份验证，消息上限 1024 字符、duration 为 0–600000 毫秒，关闭 View 清理所属通知。

可信 React 视图的 `DialogTrigger` 可传入 content 工厂，只在平台弹窗实际打开时挂载业务内容，避免未打开的表单读取数据；开关、外部点击、层级和焦点仍由平台统一管理。需要关闭后保留输入与恢复状态的内容应传入持续挂载的 React 节点。`variant`（ghost/text）和 `size`（sm/icon）消费现有 SDK 按钮样式；`options` 可传 position、width 和 beforeClose，锚点自动绑定触发按钮，关闭回调读取最新内容状态，只保护本弹层正在编辑的内容，并保持其他编辑器的恢复入口可达。属性编辑可等待原保存完成，返回 false 时平台保留弹层与输入；业务不复制开关、定位或关闭监听。显式 width 是期望宽度，通用 Dialog/Drawer 样式仍限制在当前窗口内。

`DialogTrigger` 默认点击打开。设置 `trigger="hover"` 后，鼠标停留或键盘聚焦可展开锚定浮层。鼠标可移入浮层操作。Tab 可从触发按钮进入内容。离开后收起前仍检查 `beforeClose`。触控继续用点击开关。Esc 可关闭当前浮层。

工作台只展示一个平台右键菜单。可信内置组件经 menu-react.tsx 的 useContextMenu 提供 MenuState，外层 ContextMenuProvider 负责接收、展示及清理；组件只提供条目、执行回调和返回焦点，不维护右键菜单的显示/关闭状态。独立插件继续用 connectView().openContextMenu({keys,input,x,y}) 提交已声明的菜单键，宿主保留 View、菜单 ID、权限与结果回执。

平台统一追加工作台操作：有贡献项时收纳到最后的“更多”，无贡献项时直接显示“编辑页面”和“工作台设置”。格式工具栏、模式切换和斜杠选择等普通操作菜单不追加工作台操作。设置弹窗内部的内容菜单不带工作台布局入口。

内置组件的操作按钮可传入 `anchor` 和 `workbenchActions: false`。宿主复用同一菜单，只显示组件操作。带 `aria-haspopup="menu"` 的锚点由 SDK 跟随菜单更新 `aria-expanded`。右键沿用工作台菜单。

一个右键菜单连同所有子菜单只占一个交互层。鼠标悬停展开子菜单，移出菜单区域短暂延迟后收起，允许跨过父子菜单间隙；外部点击或 Esc 一次关闭整组，不点击穿透或关闭下层弹窗。ArrowRight/Enter 进入子菜单，ArrowLeft 返回，方向键/首尾键在本层移动，触控保留点击展开。共享 ContextMenu 负责这些行为，组件不自行监听或复制。

设置、工作区管理、组件选择、悬浮侧栏、编辑器链接/图片/插入选择等统一注册。目录授权确认使用平台容器；系统文件/颜色/日期选择器和宿主无法启动时的原生错误框保留系统交互。

## 原生交互与作者边界

checkbox/radio/range/select 与 details 复用浏览器交互；通用浮层 API 复用原生 Dialog/Popover。标签页、分段选择、分页、表格排序、菜单方向键及 Tooltip 触发由调用方框架或现有组件处理。Tooltip 需 aria-describedby、悬停/焦点触发与 Esc 关闭，不能放可聚焦操作。普通操作列表不为外观滥用 ARIA menu/tree 角色；禁用链接须同时阻止导航，优先使用原生 disabled 按钮。

忙碌按钮同时设置 `disabled` 与 `aria-busy`；Spinner 装饰部分隐藏于读屏并另给状态文本；Skeleton 使用 `aria-hidden`，容器声明 `aria-busy`。表单使用真实 label/required/disabled/readonly，并关联帮助与错误文本。功能启停使用 `<input type="checkbox" role="switch">`，保持可访问名称稳定，以 `checked` 表达开关状态；鼠标和空格键沿用原生交互，禁用时使用 `disabled`。宿主设置、插件启停、声明式插件配置与业务表单共用这一开关样式。多选等选择语义继续使用普通 checkbox，部分选择通过原生 `indeterminate` 属性设置。

`@reeflat/plugin/ui` 提供 `copyText(text)`。宿主与内置组件在用户点击时调用它。Windows 由可信主窗口请求系统剪贴板写入。Android 和 Web 复用浏览器的剪贴板权限。调用方处理失败状态。

原生文件/颜色/日期等系统弹出选择器的内部外观由系统决定。此样式库覆盖常见元素与组合外观，不实现日历、富文本编辑器、虚拟表格或图表等业务功能。

## 参考与核对

优先复用 [原生 HTML 语义](https://www.w3.org/TR/using-aria/)、[Popover API](https://developer.mozilla.org/en-US/docs/Web/API/Popover_API) 和 [WAI-ARIA 组件模式](https://www.w3.org/WAI/ARIA/apg/)。Windows 中核对明暗、键盘/焦点、只读/禁用/错误、缩放、窄窗口、高对比及减少动态效果；第三方接入还需实际封包安装。仅有 CSS 声明不等于作者的业务交互已通过验收。

## 统一图标

平台、内置组件、编辑器和第三方视图共用本地 SVG 目录。图标与主题分别选择，不使用 Emoji 或字符代替应用控件图标。内置包为 [Reeflat 线性](../themes/ICONS.md)，名称与用途可从 `listIcons()` 或 [catalog.json](../../themes/reeflat-icons/catalog.json) 获取，便于开发工具和 Agent 发现。文档树使用 `reeflat-note-tree`，标题大纲使用 `reeflat-outline`；默认文档使用带正文线条的 `reeflat-notes`，均可由图标包覆盖。

```js
import {createIcon,setIcon,listIcons} from '@reeflat/plugin/ui';
const button=document.createElement('button');
button.setAttribute('aria-label','设置');
setIcon(button,'reeflat-settings');
const logo=createIcon('reeflat-logo',{size:24,label:'Reeflat'});
```

```tsx
import {Icon} from '@reeflat/plugin/icons-react';
<button aria-label="设置"><Icon name="reeflat-settings"/></button>
```

框架无关入口也可从 `@reeflat/plugin/icons` 导入；React 入口按需依赖作者现有的 React。`createIcon` 返回 SVGSVGElement，`setIcon` 只替换指定图标容器的内容，不应把含其他内容的按钮或表单当作容器。装饰图标默认 aria-hidden，图标按钮仍由调用者提供可访问名称；有独立含义时使用 `label`。

平台名称保留 `reeflat-` 前缀。扩展自有图标使用自己的扩展 key 加功能名作为命名空间；包覆盖平台图标时使用完全相同的平台名称。不把 Lucide 的原始名称作为平台 API，不因显示文案、颜色或图标包切换修改名称。未知名称不崩溃，回退为 `reeflat-help`。

同一 Document 的多个 SDK 副本共用一个图标注册状态。只在图标实际使用时读取资源，每个 Document 的资源读取串行执行，避免图标包规模挤占编辑、保存和退出通道。`connectView()` 自动接受当前窗口绑定的图标包元数据，通过同源受控资源通道加载；不传 Root、不把 SVG 塞进主题变量，也不扩大16KiB状态帧。选择变化更新已挂载 SVG，保留业务实例和输入，缺少/损坏的单项回退；各工作空间窗口独立。

`--rf-icon-size` 默认18px，`--rf-icon-color` 默认继承文字颜色，`--rf-icon-stroke-width` 默认1.25。商标保持填充路径；第三方图标资源的描边由作者在 SVG 中设定。外部 SVG 作为图片解码，不执行其中脚本、事件或页面内容。

## 可调侧栏和文档图标

宿主、设置分类及笔记侧栏复用 `bindSidebarResize(handle,{name,min,max,edge})`；React 使用 `@reeflat/plugin/sidebar-react` 的 `SidebarResizeHandle`。分隔条的父元素为侧栏，其父元素为容器；侧栏定位为 relative，布局宽度消费 `--rf-{name}-width`。拖动实时调整，释放派发 `reeflat-sidebar-width`（detail: key/width）；方向键、Shift、Home/End 可调宽度，Escape 取消当前拖动。`edge` 默认为 `end`。右侧栏使用 `start`，在分隔条上设置 `data-rf-edge="start"`。React 会输出该属性。向左拖动或按左箭头增宽右侧栏。SDK 只负责交互，Host 经 `platform.ui.sidebars.read/write` 的 state/CAS 保存当前 Root、当前设备宽度；不写入 Shared 或跨设备同步。

`@reeflat/plugin/emoji` 提供 `setDocumentIcon` 和 `bindIconPicker`；React 使用 `@reeflat/plugin/emoji-react` 的 `DocumentIcon`、`DocumentIconPicker`。业务只传 value、中文/英文 label、locale、disabled 和异步 onSelect，false 表示未确认。选择器锚定触发图标，复用 openDialog 唯一层栈。平台负责外部点击、Esc、焦点和选中后的关闭。

图标值可为 null（默认文档图标 `reeflat-notes`）、稳定的语义图标名称或内置表情 Unicode。应用的文档图标选择器提供内置名称和当前图标包新增名称。找不到资源时使用内置图形，正文解析保留已保存的标识。Fluent Emoji 和 Emojibase 数据按锁定版本生成 2,867 个本地 WebP（96px），按 hash 前两位分目录，按需读取；中文/英文名称和关键词搜索、分类及恢复默认均在同一选择器中。资源由 Host 在同源 `/_reeflat-emoji/` 提供，插件不取得文件系统权限。首次 Web dev/build 自动运行生成器；授权见 EMOJI_LICENSES.txt。

图标列表的显示值复用 `@reeflat/plugin/resource-display` 的 `resourceDisplay` 与 `defaultResourceDisplay`，字段为 `sort`（default/name/type）、`descending`、`iconSize`（small/medium/large）、`flow`（row/column）。内置 Launcher/Files 经各自 preferences/set-preferences 保存到设备级组件偏好，空白右键菜单注入“查看／排序方式”；不改变业务记录或目录。横排按行换行，竖排按当前可用高度换列，超出时只在组件内滚动。快捷启动在共享网格启用 `fitWidth`，竖排顺序保留，内容超高时纵向滚动。图标浏览容器不超过 320px 时暂用向下浏览，恢复宽度后继续原 flow，偏好不被覆盖；键盘按实际计算后的视觉方向导航。文件夹的 rf-resource-path/rf-resource-filter 工具行在窄容器中分别折叠路径与换行搜索，保留上一级及全部操作。外部Agent通过声明的同一方法和CAS state调整，不使用另一套设置接口。

## 文本合并

平台共享 TextMergeReview（packages/markdown/src/MergeReview.tsx）接收 base/local/remote、locale、canApply 与异步 onApply。重叠区域复用 @reeflat/plugin/sync 的比较计划，最终正文复用共享 Editor 的源码输入配置；业务只提供属性选择、最新版本核对和原保存入口。使用 DialogTrigger 的持久内容节点承载，关闭/返回由平台层栈处理；原输入和已编辑结果在本次挂载期间保留。比较预览与结果编辑区域共用公开主题变量 --rf-merge-height；结果编辑区受视口高度限制并在内部滚动，不另造编辑器或提交处理器。

## 移动全局搜索

清单的 `searchSources[]` 关联已有的实体来源和只读 `readOperation`。额外来源需用户在本设备启用。宿主传入 `query`、`locale`（`zh` 或 `en`）与 `limit`（1 至 5）。续读时附带 `cursor`。点击复核时改传 `entityId`，仅返回仍可读且匹配的实体。

返回 `items` 数组。每项含 `id`、`title`、`field`（`title` 或 `body`）、字符串 `version` 和可选 `snippet`。文件使用内容版本 ID，记录使用十进制修订号。还有结果时返回 `nextCursor`。分块准备未结束时同时返回 `preparing: true`。游标须校验查询与来源版本。宿主会丢弃过时的批次。检索不得写入数据或重建索引。点击复核通过后，宿主使用实体来源声明的详情操作打开主组件。

## 移动手势与返回

@reeflat/plugin/gestures 的 bindHorizontalSwipe(element,onSwipe,available,options?) 统一识别左右滑动。options 的 onStart(direction) 可拒绝本次手势，onMove(dx) 在拖动中连续提供位移，onEnd({dx,velocityX,cancelled}) 提供释放或取消，速度单位为 px/ms；不传 options 时保留松手触发的 onSwipe。编辑控件、链接、系统边缘、多指和原生横向滚动保留自己的输入。具有独立水平交互的区域使用 data-rf-horizontal-gestures，底部滚动入口使用 data-rf-ui=scroll-tabs；内层区域可绑定同一能力，不触发外层导航。返回值用于卸载清理。

bindBackNavigation(element,handler,available) 只选择最深的可见、非 inert 返回目标；handler 复用原保存/退回逻辑，不新建业务导航。浮层优先由平台层栈处理，最后退出仍经过宿主输入保护。

手机整页导航使用 @reeflat/plugin/page 的 bindPage(element,{side,onOpenChange,onPresenceChange?,beforeClose?})，不是 Dialog。side 为 left/right；返回 setOpen、begin/move/end、close、destroy，负责跟手、释放回弹、动画接管、逐层 Back/Esc、reduced-motion 和键盘焦点。onPresenceChange 在退出动画结束后通知底层恢复交互；beforeClose 返回 false 或失败时保留页面与输入。可信 React 内容复用 sdk/plugin/page-react.tsx 的 MobilePage，设置页通过 compact 使用紧凑页头，返回触控区域沿用平台尺寸。宿主设置复用同一分类元数据和设置内容，页面自身不改业务状态；普通选择器和受保护确认继续使用现有 Dialog 与全局层栈。
