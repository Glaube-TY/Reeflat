# Docker 工作台部署与恢复

仅支持 Linux amd64 和 Docker Compose v2。准备 OpenSSL。
无需源码或编译器。请从同一发行版下载 [docker-compose.yml](../deploy/docker-compose.yml)。
将文件放在独立空目录。以下命令在该目录的 Bash 中执行。
更多入口见[工作台配置](workbench.md)。

## 首次部署

默认使用 GHCR。国内可将 `x-server` 下的 `image` 行替换为相邻注释中的阿里云 ACR 行。
两行只启用一行。需要固定摘要时请保留原变量写法。

先确认目标宿主没有同名卷。已有部署请跳到恢复步骤。
只在新目录执行一次以下命令。中途失败先排查，切勿覆盖原密钥。

```bash
set -euo pipefail
umask 077
mkdir -m 700 secrets
openssl rand 32 > secrets/volume
openssl rand -hex 32 > secrets/token
openssl rand -hex 32 > secrets/password
test "$(wc -c < secrets/volume)" -eq 32
chmod 444 secrets/{volume,password,token}
```

卷密钥是恰好 32 字节的原始随机数。不要转成十六进制或追加换行。
口令和 API 令牌是两份独立文本。去除末尾空白后各至少 32 字节。
目录只允许所有者进入。三个文件分别只读挂载，容器内用户 65532 可读。
勿放入源码、环境变量、命令参数或日志。请在安全环境中从 `secrets/password` 读取登录口令。

```bash
docker compose config --quiet
docker compose up -d
docker compose ps -a
docker compose exec -T workbench /reeflat-server --healthcheck
```

默认浏览器地址为 `http://localhost:8787`，只绑定本机回环。
远程管理前先在同目录创建 `.env`。可信内网示例如下。将示例地址改为宿主的真实局域网地址。

```dotenv
REEFLAT_LISTEN=192.0.2.10
REEFLAT_PORT=8787
REEFLAT_ORIGIN=http://192.0.2.10:8787
```

来源必须与浏览器一致。用规范 HTTP 或 HTTPS 地址，不带路径、末尾斜线和默认端口。
HTTP 会明文传输口令和会话。公网访问请保留回环绑定，在同机反向代理终止 HTTPS。
设置外部 HTTPS 来源，转发原 Host，允许长连接和流式上传，禁止缓存接口响应。
不要直接暴露后端端口。更改配置后重新执行 `docker compose up -d`。

## 启动与故障处理

一次性服务 `init` 成功退出后才会启动工作台。
`reeflat-data` 保存空间、数据库、附件和卷标识。
`reeflat-config` 保存安装配置和加密配对收据。
固定卷名与目录名无关。不要执行 `docker compose down -v`。
不要随意更改 `REEFLAT_VOLUME_PREFIX`。两个卷都丢失时，显式初始化无法区分新装与全损。
重建前用 `docker volume inspect reeflat-data reeflat-config` 核对原卷。

`--healthcheck` 通过主端口检查活动世代、数据库、配对和网页资源。
遇到拒启先看 `docker compose logs init workbench`。
检查来源、文件权限、三份密钥、两卷及其挂载路径。
缺卷、错钥或配对中断时停机。保留现场，恢复同一批次的完整备份。
切勿删除标识、锁或收据来强行初始化。

旧工作台首次升级前先冷备。将旧空间目录原样放入数据卷的 `root`，
将原安装配置放入配置卷的 `installation`，保留原密钥和属主。
仅当从未配对、原空间封印有效且已独立核实原空间 ID 时，可执行以下一次性绑定。
丢失单侧配对文件时不可用本步骤。

```bash
read -r -p '原空间 ID ' space
docker compose run --rm --no-deps -e REEFLAT_SPACE_ID="$space" init --workbench --bind-existing
docker compose up -d
```

独立中枢使用 `--hub`、`/data/hub` 和[中枢配置](workbench.md)。
同样先执行 `--hub --init`。旧中枢显式绑定时允许空配置目录。
新装默认创建独立空间。仅在明确加入指定空间时向初始化进程提供合法的 `REEFLAT_SPACE_ID`。

## 停机冷备

下例使用默认卷名。自定义前缀时同步替换卷名。
提前准备本地备份工具镜像。将备份目录放在有足够空间的加密存储中。
三份密钥和业务备份应分开加密保管。只在受控环境临时合并。

```bash
set -euo pipefail
umask 077
docker pull busybox:1.37
docker compose stop -t 120
docker compose ps -a
test -z "$(docker compose ps -q --status running)"
docker volume inspect reeflat-data reeflat-config >/dev/null
mkdir -m 700 backup
for role in data config; do
  docker run --rm --network none --pull never -v "reeflat-$role:/source:ro" busybox:1.37 tar -C /source -cf - . > "backup/$role.tar"
done
tar -cf backup/private.tar secrets
cp docker-compose.yml backup/
if test -f .env; then cp .env backup/; fi
image=$(docker compose images -q workbench | head -1)
docker image inspect "$image" --format '{{json .RepoDigests}}' > backup/digests.json
docker tag "$image" reeflat-offline:0.0.1
docker save reeflat-offline:0.0.1 busybox:1.37 > backup/images.tar
(cd backup && sha256sum *.tar docker-compose.yml digests.json > SHA256SUMS)
```

确认容器正常退出。另存可信校验清单及来源摘要。
未切换宿主时可用 `docker compose up -d` 重开。
若准备接管，请保持原端停止，避免两个副本同时写入。

## 异机离线恢复

将该批备份安全送到另一台主机的空目录。核对独立保管的校验清单。
在备份目录执行以下命令。先确认无同名卷、无同名项目和端口冲突。
第二套卷使用独立前缀。原始卷保持不动。

```bash
set -euo pipefail
umask 077
sha256sum -c SHA256SUMS
docker load -i images.tar
tar -xf private.tar
chmod 700 secrets
chmod 444 secrets/{volume,password,token}
export REEFLAT_IMAGE=reeflat-offline:0.0.1
export REEFLAT_VOLUME_PREFIX=reeflat-restored
docker compose -p reeflat-restored config --quiet
for role in data config; do
  name="$REEFLAT_VOLUME_PREFIX-$role"
  if docker volume inspect "$name" >/dev/null 2>&1; then exit 1; fi
  docker volume create "$name"
  docker run --rm -i --network none --pull never -v "$name:/restore" busybox:1.37 tar -C /restore -xpf - < "$role.tar"
done
docker compose -p reeflat-restored up -d --pull never
docker compose -p reeflat-restored exec -T workbench /reeflat-server --healthcheck
```

如需更改监听和来源，请在启动前更新 `.env`。
使用含镜像变量的原版 Compose。若曾直接替换镜像行，离线时改为本地标签。
将恢复时使用的镜像、卷前缀和项目名固定在恢复目录的 `.env` 中。
项目名也可继续用 `-p reeflat-restored` 指定。
检查空间 ID、代表性笔记、附件 SHA-256 和读写后再开放服务。

## 按摘要升级与回滚

先冷备并保留原镜像。核对正式发行记录中的仓库与 SHA-256。
在 `.env` 设置 `REEFLAT_IMAGE=ghcr.io/glaube-ty/reeflat@sha256:<完整摘要>`。
执行 `docker compose pull` 和 `docker compose up -d`。核验就绪与内容。
失败时先停新服务并保留升级后的卷。使用旧摘要和升级前的成对冷备恢复到新卷。
不要让旧程序直接写入已升级的数据库。升级后新增内容需单独核对。
