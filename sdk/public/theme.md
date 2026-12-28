# @reeflat/theme

从 `@reeflat/theme` 导入 tokens 和 icons。
tokens 提供浅色与深色默认值。仅覆盖所需的语义令牌。
使用静态 SVG 图标。禁止脚本和外部引用。

Import tokens and icons from `@reeflat/theme`.
Each token has light and dark defaults. Override only the values you need.
Use static SVG icons without scripts or external references.

需要 Node.js 22.18+。请将 REEFLAT_VERIFIER 设为官方验证器的绝对路径。
可用 `cargo build --locked -p reeflat-core --bin verifier` 从源码构建。
在安装本包的项目中执行以下命令。发布前替换示例标识、作者和仓库地址。

Use Node.js 22.18+ and set REEFLAT_VERIFIER to the absolute path of the trusted verifier.
Build it with the Cargo command above. Replace the sample key, author and GitHub URL.

```sh
npm exec --offline -- reeflat-theme init sample
cd sample
npm exec --offline -- reeflat-theme check
npm exec --offline -- reeflat-theme pack
npm exec --offline -- reeflat-theme inspect package.zip
```

在 plugin.json 的 files 数组列出相对路径。打包会替换 package.zip。
检查升级可执行 `verifier --market --previous old.zip package.zip`。

List relative paths in the files array of plugin.json. Packing replaces package.zip.
Use the verifier command above to compare releases. AGPL-3.0-only.
