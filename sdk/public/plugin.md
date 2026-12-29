# @reeflat/plugin

用声明式集合保存记录。用 QuickJS 注册操作。
入口首行可从 `@reeflat/plugin` 导入具名函数。
仅支持单文件 JavaScript 和一条具名导入。请保留分号。
在操作内调用异步方法。游标只用于原查询。
写入结果未知时，用原 requestId 查收据。
确认后调用 forgetRecordWrite 释放槽位。不要盲目重发。

Use collections for records and QuickJS for operations.
Start a single JavaScript file with one named import ending in a semicolon.
Call asynchronous APIs inside operations. Keep cursors tied to their query.
Check uncertain writes by requestId before retrying. Forget confirmed receipts.
Use isReeflatError to narrow known codes. Handle other failures separately.

需要 Node.js 22.18+。请将 REEFLAT_VERIFIER 设为官方验证器的绝对路径。
可用 `cargo build --locked -p reeflat-core --bin verifier` 从源码构建。
在安装本包的项目中执行以下命令。发布前替换示例标识、作者和仓库地址。

Use Node.js 22.18+ and set REEFLAT_VERIFIER to the absolute path of the trusted verifier.
Build it with the Cargo command above. Replace the sample key, author and GitHub URL.

```sh
npm exec --offline -- reeflat-plugin init sample
cd sample
npm exec --offline -- reeflat-plugin check
npm exec --offline -- reeflat-plugin pack
npm exec --offline -- reeflat-plugin inspect package.zip
```

在 plugin.json 的 files 数组列出相对路径。打包会替换 package.zip。
将静态资源列入 files，并声明资源键。例如 `"resources":{"terms":"dictionary.bin"}`。
在操作内调用 `await readPackageResource("terms", offset, length)`。
偏移和长度按字节计。单次可读 1 至 8192 字节。
结果包含 offset、totalBytes、文件 sha256 和分片 base64。
打包后的入口脚本不能超过 1 MiB。请将大型词典等数据放在独立文件中。
默认执行 `--market` 检查。集市 ZIP 限 64 MiB。
私有包可在 check、pack 或 inspect 后加 `--local`。
检查升级可执行 `verifier --market --previous old.zip package.zip`。

List relative paths in the files array of plugin.json. Packing replaces package.zip.
List static resources in files and map each key in resources, as shown above.
In an operation, call `await readPackageResource("terms", offset, length)`.
Offsets are in bytes. Request 1 to 8192 bytes at a time.
The result includes offset, totalBytes, the file sha256 and the requested slice in base64.
Keep the bundled entry script within 1 MiB. Store large dictionaries in separate files.
The default `--market` check limits the ZIP to 64 MiB. For private packages, append `--local` to check, pack or inspect.
Use the verifier command above to compare releases. AGPL-3.0-only.
