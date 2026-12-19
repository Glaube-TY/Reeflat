import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";

const css = readFileSync(new URL("./tokens.css", import.meta.url), "utf8");
const blocks = Array.from(css.matchAll(/([^{}]+)\{([^{}]*)\}/g), match =>
  [...match[2].matchAll(/--rf-([\w-]+):\s*([^;]+);/g)].map(([, key, value]) => [key, value])
);
assert.equal(blocks.length, 4);
assert.equal(blocks.flat().length, 518);
assert.deepEqual(blocks[2], blocks[3]);
const byte = value => Math.round(value).toString(16).padStart(2, "0");

function compile(overrides) {
  const inputs = new Map([...blocks[0], ...blocks[1], ...overrides]);
  const resolved = new Map();
  const visiting = new Set();
  function resolve(key) {
    if (resolved.has(key)) return resolved.get(key);
    assert(inputs.has(key) && !visiting.has(key), key);
    visiting.add(key);
    const value = inputs.get(key)
      .replace(/var\(--rf-([\w-]+)\)/g, (_, name) => resolve(name))
      .replace(/calc\(([\d.]+)px ([+*/]) ([\d.]+)(?:px)?\)/g, (_, left, op, right) =>
        (+left * (op === "*" ? +right : op === "/" ? 1 / +right : 1) + (op === "+" ? +right : 0)) + "px")
      .replace(/rgb\((\d+) (\d+) (\d+) \/ ([\d.]+)%\)/g, (_, red, green, blue, alpha) =>
        "#" + byte(red) + byte(green) + byte(blue) + byte(alpha * 255 / 100))
      .replace(/color-mix\(in srgb,(#[0-9a-f]{6}) (\d+)%,transparent\)/g, (_, color, alpha) =>
        color + byte(alpha * 255 / 100));
    assert(!/(var|calc|rgb|color-mix)\(/.test(value), key + " " + value);
    visiting.delete(key);
    resolved.set(key, value);
    return value;
  }
  for (const key of inputs.keys()) resolve(key);
  assert.equal(resolved.size, 416);
  return Object.fromEntries(resolved);
}

const light = compile([]);
const dark = compile(blocks[2]);
const palette = theme => [theme.canvas, theme.surface, theme.accent, theme["primary-bg"]];
assert.deepEqual(palette(light), ["#f2f3f5", "#ffffff", "#245396", "#295ea8"]);
assert.deepEqual(palette(dark), ["#111317", "#181b20", "#7fb0f2", "#4c84d6"]);
const changes = Object.fromEntries(Object.entries(dark).filter(([key, value]) => value !== light[key]));
const output = "export const light = " + JSON.stringify(light, null, 2) +
  ";\n\nexport const dark = {\n  ...light," + JSON.stringify(changes, null, 2).slice(1) + ";\n";
const target = new URL("./kestrel.ts", import.meta.url);
if (process.argv.includes("--check")) assert.equal(readFileSync(target, "utf8").replaceAll("\r\n", "\n"), output);
else writeFileSync(target, output);
console.log("518 declarations, 416 tokens per mode,", Object.keys(changes).length, "resolved overrides");
