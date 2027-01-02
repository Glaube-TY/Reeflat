# fnOS x86 本地验证包

仅用于安装测试。包未签名，不可分发。需要 Python 3.11+、Node、tools/emoji 的 sharp 和固定的 Windows 或 Linux x86_64 fnpack 1.3.4。先用 Cargo 构建 x86_64-unknown-linux-musl release 目标的 reeflat-server。构建时将本机源码与 Cargo 缓存路径映射到中性目录。按 Web 构建流程生成 Reeflat/ 与同级 inventory.json。

在仓库根执行以下命令。将参数替换为真实路径。输出目录须事先创建在仓库外。

```text
python -B tools/fnos/test_package.py
node --test tools/fnos/access.test.mjs
python -B tools/fnos/package.py --fnpack FN_PACK --elf ELF --web WEB_DIR --out OUTPUT_DIR --app reeflatdev
python -B tools/fnos/package.py --fnpack FN_PACK --elf ELF --web WEB_DIR --out OUTPUT_DIR --app reeflatdev --verify
```

组包拒绝覆盖。复核模式直接读取已有包。两种模式均按构建输入逐项比对。fnpack 清单中的 checksum 用于校验格式，交付身份另记 SHA-256。工具支持渲染 reeflat 标识，实机隔离测试只使用 reeflatdev。图标来自 apps/ui/icons/reeflat-logo.svg。需要重新生成时，在无旧图标的工作副本运行 node tools/fnos/icons.mjs --render。

安装、反代、升级和恢复见 [fnOS 部署指南](../../docs/fnos.md)。
