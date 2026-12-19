# 工作台原型

请按[构建说明](build.md)准备新空间。
表格按编号筛选和排序。
内核按页返回最多 256 条模拟记录。
卡片每秒刷新十次。
帧统计使用动画回调间隔，单位为毫秒。
拖动画布面板可改变位置。
左右拖动百分比可缩放。
释放时一起提交两个面板。
长文用于输入验证，退出页面即丢弃。
图标页可保存强调色和验证回退。

Windows 最小化时销毁视图。
托盘单击或再次启动可恢复工作台。
桌面按钮切换到当前屏幕工作区。
桌面挂载依赖系统外壳的窗口结构。

## 安装外部插件

在可信的独立构建目录准备 TSX 和 NSH 清单。
安装 Node 和已固定的 NSH CLI。
仅签署已审查的插件。
私钥放在构建目录和产品空间之外。
预先创建输出目录。

```sh
npm ci --prefix tools/plugin
node tools/plugin/build.mjs App.tsx output signing-key.pem
```

构建器使用 Ed25519 PEM 私钥。
它将原生 JS 和 Web JS 一起签名。
宿主只读取输出的 `plugin.json`。
宿主所有者另行安装 `publisher.pub`。
该文件是 32 字节原始公钥。
禁止由插件包写入或覆盖。
目录须在 Web 静态根之外。
Windows 和服务端通过 `REEFLAT_PLUGIN` 指向该目录。
Android 使用应用内部的 files 目录。
安装后在插件页按“加载外部插件”。
每次加载都要重新验签。
整包上限为 256 KiB。
每端脚本上限为 128 KiB。

原生端以独立视图执行脚本。
Web 仅支持在 Worker 中计算文本结果。
隔离帧以一次性通道接收脚本。
宿主只显示结果文本。
插件可调用一次 `host.call("reading", "summary")`。
返回值为该空间的阅读分钟总数。
用 `host.post("result", String(minutes))` 回传结果。
结果最多 256 字节，建议只用短文本。
离开插件页或重新加载会撤销旧视图。
这是开发验证协议，尚无市场和在线安装器。

## 隔离服务

先生成 Web 包和 Linux 静态程序。
从仓库根目录执行以下命令。

```sh
cargo build --release --locked --target x86_64-unknown-linux-musl -p reeflat-server
docker build -t reeflat-workbench .
```

构建机须配置对应的 musl C 编译器。
镜像不含密钥和插件。
以独立新卷挂载 `/data`。
只读挂载插件目录到 `/extensions`。
通过环境变量注入 `REEFLAT_TOKEN`。
容器端口为 8080。
仅绑定可信测试网络，禁止公网暴露。
