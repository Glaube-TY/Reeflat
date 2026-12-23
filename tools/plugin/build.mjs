import { build } from "esbuild";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { sign } from "node:crypto";
import { fileURLToPath } from "node:url";

const [entry, output, signingKey] = process.argv.slice(2);
if (!entry?.endsWith(".tsx") || !output || !signingKey) throw Error("Expected App.tsx, output directory and Ed25519 PEM");
const scratch = mkdtempSync(join(tmpdir(), "reeflat-"));
if (!execFileSync("nsh", ["--version"], { encoding: "utf8" }).startsWith("nsh 0.11.0 ")) throw Error("Expected NSH 0.11.0");
execFileSync("nsh", ["build", resolve(entry), "--release", "-o", scratch], { stdio: "inherit" });
const native = readFileSync(join(scratch, "bundle.js"), "utf8");
const result = await build({
  entryPoints: [resolve(entry)], bundle: true, write: false, platform: "browser", format: "iife",
  jsxFactory: "renderNode", banner: {js:"function renderNode(tag, props, ...children){return children.join('')}"},
  minify: true, alias: { nsh: fileURLToPath(new URL("./worker.js", import.meta.url)) }
});
const payload = JSON.stringify({native, web: result.outputFiles[0].text});
const signature = [...sign(null, Buffer.from(payload), readFileSync(signingKey))];
writeFileSync(join(output, "plugin.json"), JSON.stringify({payload, signature}));
