# Docker 构建与部署

Docker 交付同源 Go 内核与共享 Web 资源。同一 Reeflat 容器提供工作台和数据中枢。Linux、云服务器、NAS，以及 Windows 和 macOS 的 Linux 容器环境均可运行适配架构的镜像。数据保存在持久卷。

## 镜像与服务

Docker 工作台和数据中枢共用 Reeflat 账号服务，支持已授权设备的增量同步。数据和中枢身份随持久卷保留。

Dockerfile 从源码生成 Web 资源和内置注册表。最终镜像包含静态 Go 内核、工作台资源、依赖许可和公共 CA。Compose 使用本机构建的 reeflat:local 镜像。

## 构建与启动

用 Compose 部署 reeflat 服务。

    docker compose build reeflat

仅首次部署时，先核对挂载和密钥。确认卷为全新空卷后，执行一次初始化。

    docker compose run --rm --no-deps reeflat --backend=docker --root=/data/root --create

已有空间直接运行以下命令。

    docker compose up -d --no-build reeflat
    docker compose ps

启动前在宿主受保护配置中提供：

- REEFLAT_SERVER_KEY：客户端设备的独立 32 字节秘密，可用 64 位十六进制表示；不与其他设备共用。
- REEFLAT_HTTP_TOKEN_FILE：宿主 API 管理密钥文件，32–256 字节，不含空白；保留原密钥即可维持现有 HTTP／MCP 连接。
- REEFLAT_ACCESS_PASSWORD_FILE：宿主 Web 密码校验文件；与 API 密钥分开，以只读 secret 挂载。文件须可由容器用户读取，不能进入源码、镜像或同步数据。
- 账号服务固定为 `https://api.reeflat.cn/api/reeflat`。工作台与中枢均使用系统证书信任。

中枢启动必须取得上述可信服务的授权验证公钥；不接受请求方自带公钥作为签发者。签发私钥和渠道凭据仅由阿里云后台管理。

Reeflat 使用 /data/root。先配置 TLS，再在「账号与同步」启用数据中枢。

### 设置 Web 密码

内核 --hash-web-password 从标准输入读取一行密码并输出加盐校验文件，不打开 Root 或网络服务。Linux 宿主示例：

    umask 077
    mkdir -p secrets
    read -rs -p "Web password: " REEFLAT_WEB_PASSWORD; echo
    printf "%s" "$REEFLAT_WEB_PASSWORD" | docker run --rm -i reeflat:local --hash-web-password > secrets/access-password.json
    unset REEFLAT_WEB_PASSWORD

将校验文件设为容器用户可读的受保护文件，并把其绝对路径写入 REEFLAT_ACCESS_PASSWORD_FILE。采用 PBKDF2-HMAC-SHA256、独立随机盐及 600000 次迭代，依据 [OWASP 密码存储建议](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html)。未配置该变量的手动部署仍可用原管理密钥登录；不存在默认密码。

## 网络入口

容器默认端口为 8787。Web、中枢 `/api/sync/`、局域网加速 `/api/sync/peer/`、`/api` 和 `/mcp` 共用主服务。Compose 默认发布回环地址。局域网访问需配置可达的主机地址。握手和空间加入要求协议 1。缺失或不匹配时返回 HTTP 426。未知业务域的事务暂存，等待客户端支持。以 `--tls-cert` 和 `--tls-key` 配置内核 HTTPS。证书名称须匹配客户端连接地址。远端的 TLS 公钥须与绑定的指纹一致。

中枢通过账号服务登记 HTTPS 地址。可选 `REEFLAT_HUB_PUBLIC_ADDRESS` 须匹配证书名称。客户端优先探测局域网地址。公网代理须支持 SSE、Blob 上传及相同的 TLS 公钥身份。主进程可用 `--http-alias-addr` 兼听另一个地址。健康检查使用实际 `/health`。自签发证书可用 `--healthcheck --tls-cert=/run/secrets/tls-cert.pem` 核对。

飞牛的快捷入口取自端口信息，链接协议跟随飞牛管理页。host 网络保留 LAN 发现时，可提供端口声明作为入口元数据；它不建立实际端口转发。HTTP 管理页可将入口指向 --http-redirect-addr 配置的跳转端口，仅接受 GET／HEAD，固定跳到具体 --http-addr 的 HTTPS 根地址；该端口不提供工作台、登录或 API。HTTPS 管理页直接使用主 HTTPS 端口。

Web 密码只用于同源 POST /api/auth/login 校验，成功后浏览器在当前标签页会话中保存已有的管理 Bearer；不保存密码、不将凭据放入 URL。登录入口限制请求体与尝试次数；错误密码、跨源请求及未认证业务请求被拒绝。Bearer 只授权当前挂载的唯一 Root，不是账号登录或同步成员凭据；可信用户接口使用原 API 密钥。外部 Agent 接口使用会话凭据。

中枢在握手中验证权益证明及设备签名。后续请求使用与会话、代次和中枢绑定的短租约。HTTP、MCP、SDK 和界面仍复用唯一 Broker 及处理器。

## 数据与更新

卷持久化 /data。Root 位于 /data/root。中枢日志、游标、检查点和对象均随该 Root 保存。常规启动即使带有 `--auto-create` 也拒绝重建空卷。请检查卷和原密钥。未知或损坏目录保留并拒绝写入。

先核验有效 Root 与 TLS 密钥。在容器工作台登录同一账号后启用数据中枢。客户端从设备列表或通过地址与公钥指纹绑定。中枢管理员批准经过验证的成员。新客户端经检查点与增量恢复，保留设备身份。同步传输范围与回执见 [同步设计](SYNCHRONIZATION.md)。

离线打包时，网页目录使用 0755，网页文件使用 0644。容器运行用户须能读取网页和 API 文档。更新后检查 `/health`、工作台首页和 `/api/docs/`。首页和文档须返回 HTTP 200。

更新镜像后执行同一组 up 命令，保留卷与宿主秘密。正常停止先排空 HTTP、取消同步并关闭 Root；WAL 冷开仍先保留原文件、验证受保护副本和完整数据关系。不得使用 down -v、删除卷或重新初始化来处理启动失败。

已有 NAS 更新沿用实际容器、卷、受信证书和账号来源。数据处理前先核对授权与可恢复性。GlaubePlatform 仅处理账号、权益和发现。

## 扩展信任与安全模式

管理者用 Web 密码或管理密钥登录后，可在集市确认信任。同一实例的所有浏览器共享该空间的决定。默认空间位于 `/data/root`。信任设置位于同一持久卷的 `/data/.reeflat-settings/application-settings.sqlite`。自定义空间路径时，保留其同级私有目录。确保容器用户可读写。设置不可用时暂停第三方扩展。

以 `--safe-mode` 或 `REEFLAT_SAFE_MODE=1` 启动容器。内置模块仍可用。管理网页可停用或卸载故障包。所有管理会话共享启动进度。刷新或关闭网页不影响服务。

退出安全模式时，由部署者先停止容器。撤掉强制参数和环境变量。仅移除数据卷中与空间目录同级的 `.reeflat-safe-mode` 标记。保留原数据卷和启动记录，再启动容器。网页只提供操作指引和重连状态。

## 浏览器工作台与接口

启动后打开完整版 HTTPS 地址，使用配置的访问密码进入。Windows 与 Docker 使用同一 Web 工作台、设置、Notes/Tasks、共享编辑器、插件管理、主题和图标，浏览器刷新不创建新 Root。同步到达的第三方包须在本机信任后才能运行。独立 Web View 使用平台租约、隔离文档和 MessageChannel，宿主令牌不进入插件。组件菜单、通知、主题与图标仍复用 SDK；普通原生桌面操作按实际能力隐藏或拒绝。

认证后的 GET /api/catalog、/api/openapi.json 和 POST /api/operations/<operationId> 来自当前 Broker；/api/broker 供共享 Web 使用。/api/docs/ 提供同源 Swagger UI，页面和资源不含空间秘密，业务规范仍需 Bearer。POST /mcp 与 /mcp/plugins/<key> 使用官方 Go MCP SDK 的无状态 Streamable HTTP，支持分层目录与实际方法，遵守 providedApis/transports。Docker 不伪造 Windows 原生交付回执，也不提供无意义的 reeflat_observe。

POST /api/views/render 仅承载通过当前管理认证的插件隔离文档：同源、受限 POST 正文，禁止查询令牌、跨源表单与任意业务调用。它是展示传输，所有业务仍走同一 Broker。不要将浏览器管理密钥当作同步成员证明。

## 浏览器适配

可信内置组件复用平台 View、编辑器、弹层和公开操作；正常离页释放 View，服务不因镜像更新搬迁业务数据。Windows 外部目录、系统启动与通知能力不会自动映射到 NAS 浏览器。

浏览器工作台根据宿主能力公开插件和操作。部署后用实际浏览器核对首页、身份验证和目标设备的同步。
