import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";

const input = readFileSync(new URL("./tokens.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const rules = [];
function parseStyles(source, media = "") {
  let index = 0;
  while (index < source.length) {
    const start = source.indexOf("{", index);
    if (start < 0) { assert.equal(source.slice(index).trim(), ""); break; }
    const selector = source.slice(index, start).trim();
    let limit = start + 1, depth = 1;
    while (limit < source.length && depth) {
      if (source[limit] === "{") depth++;
      if (source[limit] === "}") depth--;
      limit++;
    }
    assert.equal(depth, 0);
    const body = source.slice(start + 1, limit - 1);
    if (selector.startsWith("@media")) {
      assert.equal(selector, "@media (prefers-color-scheme: dark)");
      parseStyles(body, "dark");
    } else {
      assert([":root", ":where(:root)", ":where(:root[data-rf-mode=dark])", ":where(:root:not([data-rf-mode=light]))"].includes(selector));
      const declarations = body.split(";").map(declaration => declaration.trim()).filter(Boolean).map(declaration => {
        const match = /^--rf-([\w-]+):\s*([\s\S]+)$/.exec(declaration);
        assert(match);
        return [match[1], match[2]];
      });
      rules.push({ selector, media, declarations });
    }
    index = limit;
  }
}
parseStyles(input);
assert.equal(rules.length, 4);
assert.equal(rules.flatMap(rule => rule.declarations).length, 518);
const target = new URL("./kestrel-rules.json", import.meta.url);
const encoded = JSON.stringify(rules, null, 0) + "\n";
if (process.argv.includes("--check")) assert.equal(readFileSync(target, "utf8").replaceAll("\r\n","\n"), encoded);
else writeFileSync(target, encoded);
