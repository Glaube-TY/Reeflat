# 在飞牛 fnOS 上使用 Reeflat

适用于 x86_64 设备。原生包直接运行工作台和同步中枢，不需要 Docker。当前仅提供本地构建和校验流程。未签名的测试包只用于隔离验证。不要安装来源不明的包。

## 安装和认领

1. 在应用中心选择手动安装。核对包名、来源和 SHA-256。选择存储卷和未占用的端口。默认使用 48479。
2. 在可信局域网打开 `http://NAS私网IPv4:端口`。使用实际地址。不要把这个端口映射到公网。
3. 浏览器生成 12 位请求编号。管理员核对本人浏览器中的编号。在应用配置中填入编号，访问方式保持不变。不要确认陌生人的请求。
4. 五分钟内回到同一浏览器标签页。设置并确认至少 12 个字符的独立强口令。编号过期后请重新发起。
5. 工作台使用一个管理身份。获知口令的人可访问整个工作台。请勿把口令当作多用户权限控制。登录后在同一标签页访问 `/password` 可修改口令。改密后所有浏览器都需重登。

## 独立 HTTPS 反向代理

先完成局域网认领。也可在安装前备好反代，并在安装时选用。首次认领仍须在局域网直连完成。

在同一台设备上配置独立域名、有效证书和 HTTPS 监听。该域名的 HTTPS 服务须接受本机回环连接。把根路径代理到 `http://127.0.0.1:48478`。此端口只供本机可信代理使用。不要转发其他明文入口。不要与工作台端口共用。仅在本机进程可信时启用。

以下为 Nginx 的 HTTPS 虚拟主机片段。请使用实际域名。非默认端口须包含在 Host 和来源中。

```nginx
location / {
    proxy_pass http://127.0.0.1:48478;
    proxy_http_version 1.1;
    proxy_set_header Host $http_host;
    proxy_set_header X-Forwarded-Proto https;
    proxy_set_header Forwarded "";
    proxy_set_header X-Forwarded-For "";
    proxy_set_header X-Forwarded-Host "";
    proxy_set_header X-Forwarded-Port "";
    proxy_set_header Connection "";
    proxy_buffering off;
    proxy_request_buffering off;
    proxy_cache off;
    client_max_body_size 0;
}
```

代理须保留浏览器原始 Origin。清除客户端传入的所有转发头，只由代理写入 HTTPS 协议头。不要改写路径或注入其他 X-Forwarded-* 头。确保代理允许访问 `/.well-known/reeflat-proxy`。按站点策略配置连接、请求速率和资源预算。

在应用配置中选择局域网与 HTTPS 反代。填写如 `https://notes.example.org` 的规范来源。只接受小写域名和可选端口。默认 443 省略。不要填路径、尾部斜线、账号、通配符或统一网关地址。服务用系统证书信任链和本机回环验证反代。验证失败时检查证书、端口和转发头。失败不会切换当前入口。变更生效后请重新登录。选择仅局域网可停用反代。反代只验证到本机，外部 DNS 和网络可达性需另行核对。

## 连接同步中枢

在工作台的「设置 → 账号与同步」登录，按提示开启同步、设置同步密码并选择本机作为中枢。同步密码与工作台登录口令独立。其他设备登录同一账号后选择对应中枢。使用客户端可达的私网 IPv4 与工作台端口。跨网时，将对外访问地址设置为已验证的 HTTPS 来源。不要使用 `/app/<id>/`。

独立桶的局域网缓存只在符合条件的私网 IPv4 直连通道提供。它使用 HTTP/1.1 协议升级。经反代访问时不提供缓存，设备从原存储读取。

## 升级、卸载和灾备

先确认同步完成，在应用中心停止应用。一次性冷备同一安装的以下三个子目录。保留原属主、权限、全部隐藏文件和目录结构。备份含卷密钥和口令验证记录，请加密并独立保存。

| 包目录 | 子目录 | 内容 |
| --- | --- | --- |
| var | reeflat | 空间、数据库与附件 |
| etc | reeflat | 安装身份、配对收据、卷密钥、口令记录 |
| home | reeflat | 初始化、认领与入口状态 |

升级请选择同一标识的覆盖安装。重启后用原口令登录，核对笔记与附件。遇到拒启先保留现场。不要删收据、重建密钥或重新认领。恢复时先停止应用，再还原同一切点的三份目录。使用当前包用户作为属主。私有目录设为 0700，普通文件设为 0600。请勿使用额外 ACL、软链接或硬链接。不要同时启动两份相同身份的副本。

仅在 fnOS 1.2.1202 验证了默认卸载后保留数据。其他版本或清理选项可能删除数据。迁移、升级或卸载前务必先完成独立冷备。

## 构建与校验

参照[构建基线](build.md)准备 Rust、Node 和 NSH。使用 Python 3.11+、musl 工具链及 [fnpack 1.3.4](https://developer.fnnas.com/docs/cli/fnpack/) 的 x86_64 发行件。打包工具固定校验 Windows 和 Linux 的工具摘要。以下命令在 Linux 仓库根执行。先将 FN_PACK 指向已核验的可执行文件。使用仓库外的空目录保存结果。

```bash
set -eu
rustup target add x86_64-unknown-linux-musl
npm ci --ignore-scripts
npm ci --prefix tools/emoji --ignore-scripts
npm ci --prefix tools/services --ignore-scripts
(cd apps/ui && "$REEFLAT_NSH" build -o dist/native && "$REEFLAT_NSH" package --target web -o dist/web)
node tools/emoji/build.mjs apps/ui/dist/native apps/ui/dist/web/Reeflat
node tools/docker-assets.mjs
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="--remap-path-prefix=$HOME=/build/toolchain --remap-path-prefix=$PWD=/build/src"
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --locked --release --target x86_64-unknown-linux-musl -p reeflat-server
out=$(mktemp -d)
args=(--fnpack "$FN_PACK" --app reeflatdev --web apps/ui/dist/web --elf target/x86_64-unknown-linux-musl/release/reeflat-server --out "$out")
python3 -B tools/fnos/package.py "${args[@]}"
python3 -B tools/fnos/package.py "${args[@]}" --verify
```

覆盖测试时，两条打包命令都追加 `--revision 1`。仅 reeflatdev 支持该参数。它不改变应用版本。手动校验工作流只构建和检查，不签名、不分发。
