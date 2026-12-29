import assert from "node:assert/strict";
import {inspectForms} from "./check-forms.mjs";

const primitive="apps/ui/FormControls.tsx";
const view="plugins/example/src/views/main.tsx";
const helper="apps/ui/native-appearance.ts";
const valid='import {Input as HostInput} from "nsh/base"; export function Input(){return <HostInput/>}';
function inspect(source,form=valid,theme=""){
 return inspectForms(new Map([[primitive,form],[view,source],[helper,theme],["apps/ui/control-colors.ts",""],["apps/ui/LayerWitness.tsx",'import {Input} from "nsh/base"']]));
}
const allowed=[
 'import {RichEditor, TextView, Slider, Progress, Tooltip, type Input} from "nsh/base"',
 'import type {Select as Menu} from "nsh/base"',
 'export type {Switch} from "nsh/base"',
 'export {type Checkbox} from "nsh/base"',
 'import {Input as Field} from "../../../../apps/ui/FormControls"',
 'const value=<Field/>'
];
assert.deepEqual(inspect(allowed.join(";\n")),{[view]:1});
for(const source of [
 'import {Input} from "nsh/base"',
 'import {type InputProps, Select as Dropdown} from "nsh/base"',
 'import * as UI from "nsh/base"; const value=<UI.Switch/>',
 'export {Checkbox as Tick} from "nsh/base"',
 'export * from "nsh/base"',
 'export * as Fields from "nsh/base"',
 'const controls=await import("nsh/base")',
 'const {Input:Field}=require("nsh/base")',
 'import Fields=require("nsh/base")',
 'import {Input} from "../../../../apps/ui/LayerWitness"'
])assert.throws(()=>inspect(source),/unmanaged form|production import/);
assert.throws(()=>inspect("",valid+";export {HostInput}"),/must stay inside/);
assert.throws(()=>inspect("",'import {appearanceTokens} from "./native-appearance"','import "../../plugins/example/src/views/main"'),/invalid form dependency/);
for(const origin of ["./App","./SettingsWindow","./LayerHost","./workbench","./FormControls","./other"]){
 assert.throws(()=>inspect("",'import "'+origin+'"'),/invalid form dependency/);
}
inspect("",'import {controlColors} from "./control-colors"');
assert.throws(()=>inspect("",'import {buttonPaint} from "./control-colors"'),/only control colors/);
const reading='import {appearanceTokens as theme} from "./native-appearance"';
assert.throws(()=>inspect("",reading,'export * from "./FormControls"'),/cycle/);
assert.throws(()=>inspect("",'import {attachAppearance} from "./native-appearance"'),/only theme tokens/);
assert.deepEqual(inspect("",reading+'; import type {App} from "./App"','import type {Input} from "./FormControls"'),{});
console.log("Form symbol, fixture, dependency and cycle checks passed");
