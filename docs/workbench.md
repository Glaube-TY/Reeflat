# 工作台宿主

Windows 和 Android 通过 NSH 调用 Rust。
插件视图受租约和权限限制。
后台服务在独立的 QuickJS 运行器中执行。
在工作台中打开笔记、任务和其他已启用的组件。未启用的扩展可在设置中管理。

## 服务部署

直接部署请阅读[Docker 部署与冷备恢复](docker.md)。下列命令供自行构建镜像时使用。

按[构建说明](build.md)生成 Web 资产。
从仓库根目录构建 Linux 静态程序和所需镜像。

```sh
cargo build --release --locked --target x86_64-unknown-linux-musl -p reeflat-server
node tools/docker-assets.mjs
docker build --target hub -t reeflat-hub .
docker build --target workbench -t reeflat-workbench .
```

镜像分别使用 `--hub` 和 `--workbench`。
只在两个全新空卷上追加 `--init`。配对成功后常规启动只打开已有空间。
已有配对的卷重跑初始化只核验收据。安装配置和数据需要分卷持久化。
镜像以用户和组 65532 运行。使用显式命名卷保留初始权限。

| 配置 | 要求 |
| --- | --- |
| REEFLAT_ORIGIN | 外部 HTTP 来源，如 http://10.0.0.2:8787，不含路径 |
| REEFLAT_BIND | 镜像默认监听 0.0.0.0:8787 |
| REEFLAT_SECRET_FILE | 卷保护密钥，默认 /run/secrets/volume，32 个随机字节 |
| REEFLAT_SPACE、REEFLAT_SETTINGS | 工作台空间和安装配置，默认 /data/root、镜像内 /config/installation |
| REEFLAT_WEB | 工作台静态资源，镜像默认 /web |
| REEFLAT_TOKEN_FILE、REEFLAT_PASSWORD_FILE | API 令牌和浏览器口令分别存放，至少 32 字节 |
| REEFLAT_EPOCH、REEFLAT_ACCOUNT、REEFLAT_ACCOUNT_KEYS | 中枢世代、账号标识和验签密钥集路径 |
| REEFLAT_HUB_STORE | 独立中枢存储，默认 /data/hub |

独立中枢拒绝 `REEFLAT_SPACE`，不提供工作台入口。
工作台模式下，`REEFLAT_API=0` 关闭浏览器与业务接口。
`REEFLAT_HUB=0` 独立关闭中枢。
`--healthcheck` 访问主监听端口的 `/health`，不连接账号服务。
向服务发送 SIGTERM 可请求排空。

## 访问

Docker 仅提供 HTTP。请在可信局域网内使用。
HTTP 不加密口令和会话。请勿将端口暴露到公网。
浏览器通过同源 `POST /api/auth/login` 登录。
会话保存在当前标签页。不要在 URL 中传令牌。
API 客户端使用 Bearer 令牌访问 `/api/catalog` 和 `/api/openapi.json`。
`/api/docs` 从本机加载 Swagger UI。
`/mcp` 和 `/mcp/plugins/{key}` 按传输方式和插件筛选操作。
