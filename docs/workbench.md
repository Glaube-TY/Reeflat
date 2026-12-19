# 工作台宿主

Windows 和 Android 通过 NSH 调用 Rust。
插件视图受租约和权限限制。
后台服务在独立的 QuickJS 运行器中执行。
界面尚处于启动阶段。

## 服务部署

按[构建说明](build.md)生成 Web 资产。
从仓库根目录构建 Linux 静态程序和所需镜像。

```sh
cargo build --release --locked --target x86_64-unknown-linux-musl -p reeflat-server
docker build --target hub -t reeflat-hub .
docker build --target workbench -t reeflat-workbench .
```

镜像分别使用 `--hub` 和 `--workbench`。
首次初始化空卷时显式追加 `--create`。
重启时移除该参数。
允许用户和组 65532 写入独立的 `/data` 卷。
不要将卷内数据或密钥挂到 Web 目录。

| 配置 | 要求 |
| --- | --- |
| REEFLAT_ORIGIN | 外部 HTTPS 来源，不含路径 |
| REEFLAT_TLS_CERT、REEFLAT_TLS_KEY | 证书链与私钥的容器内路径 |
| REEFLAT_BIND | 镜像默认监听 0.0.0.0:8787 |
| REEFLAT_REVERSE_PROXY | 设为 1 时只允许回环监听。代理负责 TLS 并保留 Host |
| REEFLAT_SECRET_FILE | 卷保护密钥，默认 /run/secrets/volume，32 个随机字节 |
| REEFLAT_SPACE、REEFLAT_SETTINGS | 工作台空间和安装配置，默认 /data/root、/data/installation |
| REEFLAT_WEB | 工作台静态资源，镜像默认 /web |
| REEFLAT_TOKEN_FILE、REEFLAT_PASSWORD_FILE | API 令牌和浏览器口令分别存放，至少 32 字节 |
| REEFLAT_EPOCH、REEFLAT_ACCOUNT、REEFLAT_ACCOUNT_KEYS | 中枢世代、账号标识和验签密钥集路径 |
| REEFLAT_HUB_STORE | 独立中枢存储，默认 /data/hub |

独立中枢拒绝 `REEFLAT_SPACE`，不提供工作台入口。
工作台模式下，`REEFLAT_API=0` 关闭浏览器与业务接口。
`REEFLAT_HUB=0` 独立关闭中枢。
仅在容器内使用回环端口 8080 进行健康检查。
向服务发送 SIGTERM 可请求排空。

## 访问

浏览器通过同源 `POST /api/auth/login` 登录。
会话保存在当前标签页。不要在 URL 中传令牌。
API 客户端使用 Bearer 令牌访问 `/api/catalog` 和 `/api/openapi.json`。
`/api/docs` 从本机加载 Swagger UI。
`/mcp` 和 `/mcp/plugins/{key}` 按传输方式和插件筛选操作。
