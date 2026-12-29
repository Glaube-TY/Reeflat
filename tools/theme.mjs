import {createHash} from "node:crypto";
import assert from "node:assert/strict";
import {existsSync,readFileSync,writeFileSync} from "node:fs";

const args=process.argv[1]===import.meta.filename?process.argv.slice(2):[];
assert(args.length===0 || args.length===1 && ["--write","--check"].includes(args[0]),"Use --check or --write");
const path=name=>new URL("../"+name,import.meta.url);
const read=name=>readFileSync(path(name),"utf8");
assert(!existsSync(path("apps/ui/tokens.css")),"Unexpected duplicate tokens.css");
const {appearance}=JSON.parse(read("themes/kestrel-web/plugin.json"));
assert.equal(appearance.entry,"tokens.css");
assert(appearance.resources.includes(appearance.entry));

const rules=[];
function parseStyles(source,media=""){
  let cursor=0;
  while(cursor<source.length){
    const start=source.indexOf("{",cursor);
    if(start<0){ assert.equal(source.slice(cursor).trim(),""); break; }
    const selector=source.slice(cursor,start).trim();
    let limit=start+1,depth=1;
    while(limit<source.length&&depth){
      if(source[limit]==="{")depth++;
      if(source[limit]==="}")depth--;
      limit++;
    }
    assert.equal(depth,0);
    const body=source.slice(start+1,limit-1);
    if(!media && selector==="@media (prefers-color-scheme: dark)"){
      parseStyles(body,"dark");
    }else{
      const declarations=body.split(";").map(item=>item.trim()).filter(Boolean).map(item=>{
        const match=/^--rf-([\w-]+):\s*([^:{}]+)$/.exec(item);
        assert(match,item);
        return [match[1],match[2]];
      });
      assert.equal(new Map(declarations).size,declarations.length,"Duplicate token in "+selector);
      rules.push({selector,media,declarations});
    }
    cursor=limit;
  }
}
parseStyles(read("themes/kestrel-web/tokens.css").replace(/\/\*[\s\S]*?\*\//g,""));
assert.deepEqual(rules.map(({selector,media})=>[selector,media]),[
  [":root",""],[":where(:root)",""],[":where(:root[data-rf-mode=dark])",""],
  [":where(:root:not([data-rf-mode=light]))","dark"]
]);
assert.deepEqual(rules[2].declarations,rules[3].declarations);

const reference=/var\(--rf-([\w-]+)\)/g;
function byte(value){
  assert(value>=0&&value<=255);
  return Math.round(value).toString(16).padStart(2,"0");
}
function validLiteral(key,value){
  if(key.endsWith("font-family"))return /^[\w" ,\-]+$/.test(value);
  if(key.endsWith("-shadow")&&value!=="none")return value.split(", ").every(layer=>/^(?:inset )?(?:-?\d+(?:px)? ){3,4}(?:transparent|#[\da-f]{8})$/.test(layer));
  if(key.endsWith("-easing"))return /^cubic-bezier\((?:\d*\.?\d+, *){3}\d*\.?\d+\)$/.test(value);
  if(key==="summary-preview-height")return /^min\(\d+rem, \d+dvh\)$/.test(value);
  return value.split(" ").every(part=>/^(?:#[\da-f]{3}|#[\da-f]{6}(?:[\da-f]{2})?|light|dark|solid|transparent|none|inherit|underline|line-through|currentColor)$/.test(part)
    || /^-?\d*\.?\d+(?:px|ms|rem|em|dvh|%)?$/.test(part)&&Number.isFinite(parseFloat(part)));
}
function compile(active){
  const inputs=new Map(active.flatMap(rule=>rule.declarations));
  const resolved=new Map(),visiting=new Set();
  function resolve(key){
    if(resolved.has(key))return resolved.get(key);
    assert(inputs.has(key)&&!visiting.has(key)&&visiting.size<64,key);
    visiting.add(key);
    const value=inputs.get(key)
      .replace(reference,(_,name)=>resolve(name))
      .replace(/calc\(([\d.]+)px ([+*/]) ([\d.]+)(px)?\)/g,(_,left,op,right,unit)=>{
        assert.equal(op==="+",Boolean(unit));
        return (op==="+"?Number(left)+Number(right):op==="*"?left*right:left/right)+"px";
      })
      .replace(/rgb\((\d+) (\d+) (\d+) \/ ([\d.]+)%\)/g,(_,red,green,blue,alpha)=>
        "#"+byte(red)+byte(green)+byte(blue)+byte(alpha*255/100))
      .replace(/color-mix\(in srgb,(#[0-9a-f]{6}) (\d+)%,transparent\)/g,(_,rgb,alpha)=>rgb+byte(alpha*255/100));
    assert(value.length<=4096&&validLiteral(key,value),key+" "+value);
    visiting.delete(key);
    resolved.set(key,value);
    return value;
  }
  for(const key of inputs.keys())resolve(key);
  assert.equal(resolved.size,416);
  return Object.fromEntries(resolved);
}
const light=compile(rules.slice(0,2)),dark=compile(rules.slice(0,3));
export {light,dark};
export const iconNames=JSON.parse(read("themes/kestrel-web/icons/catalog.json")).icons.map(icon=>icon.name);
assert.equal(new Set(iconNames).size,iconNames.length);
assert.deepEqual(iconNames,[...read("apps/ui/icons.ts").matchAll(/^  "([^"]+)": icon\d+/gm)].map(match=>match[1]));
assert.equal(iconNames.length,128);
const contract=[Object.keys(light).map(name=>"--rf-"+name).sort(),iconNames];
assert.deepEqual(Object.keys(dark).sort(),Object.keys(light).sort());
assert.equal(createHash("sha256").update(JSON.stringify(contract)).digest("hex"),"74406775622bbd820484f396c1ea7108d2ea1b53904a40df241630ea5f234dbc");
for(const color of [light.canvas,light.surface,dark.canvas,dark.surface])assert.match(color,/^#[\da-f]{6}$/);
const palette=theme=>[theme.canvas,theme.surface,theme.accent,theme["primary-bg"]];
assert.deepEqual(palette(light),["#f5f5f7","#ffffff","#005bbf","#0065d9"]);
assert.deepEqual(palette(dark),["#141416","#1f1f22","#88bfff","#65acff"]);
const changes=Object.fromEntries(Object.entries(dark).filter(([key,value])=>value!==light[key]));
const typescript="export const light = "+JSON.stringify(light,null,2)+
  ";\n\nexport const dark = {\n  ...light,"+JSON.stringify(changes,null,2).slice(1)+";\n";

function replaceOnce(source,pattern,replacement){
  const matches=[...source.matchAll(pattern)];
  assert.equal(matches.length,1,String(pattern));
  return source.replace(pattern,()=>replacement);
}
function cssVars(theme){
  return {background:theme.canvas,foreground:theme.text,card:theme.surface,muted:theme["surface-soft"],
    "muted-foreground":theme["text-muted"],primary:theme["primary-bg"],"primary-foreground":theme["primary-fg"],border:theme.border};
}
function nsh(source){
  const colors={light:cssVars(light),dark:cssVars(dark)};
  const projected=replaceOnce(source,/"cssVars"\s*:\s*\{\s*"light"\s*:\s*\{[^{}]*\},\s*"dark"\s*:\s*\{[^{}]*\}\s*\}/g,
    '"cssVars": '+JSON.stringify(colors,null,2).replaceAll("\n","\n    "));
  const expected=JSON.parse(source);
  expected.theme.cssVars=colors;
  assert.deepEqual(JSON.parse(projected),expected);
  return projected;
}

function colorref(color,surface){
  assert.match(color,/^#[\da-f]{6}(?:[\da-f]{2})?$/);
  const alpha=color.length===9?parseInt(color.slice(7),16)/255:1;
  const channel=(rgb,index)=>parseInt(rgb.slice(index,index+2),16);
  return [5,3,1].map(index=>byte(channel(color,index)*alpha+channel(surface,index)*(1-alpha))).join("");
}
function nativeColors(mode,theme){
  const fields={canvas:theme.canvas,surface:theme.surface,text:theme.text,secondary:theme["text-secondary"],primary:theme["primary-bg"],border:theme.border,
    on_primary:theme["primary-fg"],hover:theme["primary-hover"],pressed:theme["primary-active"],focus:theme["focus-color"],
    outline:theme["border-strong"],hot:theme["surface-hover"],selected:theme["surface-selected"]};
  return Object.entries(fields).map(([name,value])=>"pub const "+mode+"_"+name.toUpperCase()+": u32 = 0x"+colorref(value,theme.surface)+";\n").join("");
}

function android(source,night){
  if(!night){
    source=replaceOnce(source,/<resources>(?:\s*<color name="reeflat_canvas_(?:light|dark)">[^<]*<\/color>)*/g,
      '<resources>\n    <color name="reeflat_canvas_light">'+light.canvas+'</color>\n    <color name="reeflat_canvas_dark">'+dark.canvas+'</color>');
  }
  source=replaceOnce(source,/<item name="android:windowBackground">[^<]+<\/item>/g,
    '<item name="android:windowBackground">'+(night?dark:light).canvas+'</item>');
  return replaceOnce(source,/<item name="android:windowLightStatusBar">[^<]+<\/item>(?:\s*<item name="android:windowLightNavigationBar">[^<]+<\/item>)?/g,
    '<item name="android:windowLightStatusBar">'+!night+'</item>');
}

function loginStyles(form){
  const dependencies=new Map();
  for(const {declarations} of rules){
    for(const [key,value] of declarations){
      if(!dependencies.has(key))dependencies.set(key,[]);
      dependencies.get(key).push(value);
    }
  }
  const needed=new Set();
  function include(value){
    for(const [,key] of value.matchAll(reference)){
      assert(dependencies.has(key),key);
      if(needed.has(key))continue;
      needed.add(key);
      for(const expression of dependencies.get(key))include(expression);
    }
  }
  include(form);
  const selectors=[":host",":host",":host([data-rf-mode=dark])",":host(:not([data-rf-mode=light]))"];
  return rules.map(({media,declarations},index)=>{
    const indent=media?"  ":"";
    const lines=declarations.filter(([key])=>needed.has(key)).map(([key,value])=>indent+"  --rf-"+key+": "+value+";");
    assert(lines.length>0);
    const block=indent+selectors[index]+" {\n"+lines.join("\n")+"\n"+indent+"}\n";
    return media?"@media (prefers-color-scheme: "+media+") {\n"+block+"}\n":block;
  }).join("");
}
function browser(source){
  const colors=theme=>({background:theme["primary-bg"],color:theme["primary-fg"]});
  source=replaceOnce(source,/^const uploadColors=.*;$/gm,"const uploadColors="+JSON.stringify({light:colors(light),dark:colors(dark)})+";");
  const start='root.innerHTML = `<style>\n';
  const opening=source.indexOf(start);
  const body=source.indexOf(":host { color-scheme:",opening);
  const end=source.indexOf("</style>",body);
  assert(opening>=0&&body>opening&&end>body);
  return source.slice(0,opening+start.length)+loginStyles(source.slice(body,end))+source.slice(body);
}

const outputs={
  "apps/ui/kestrel-rules.json":JSON.stringify(rules)+"\n",
  "apps/ui/kestrel.ts":typescript,
  "apps/ui/nsh.json":nsh(read("apps/ui/nsh.json")),
  "apps/desktop/src/theme.rs":nativeColors("LIGHT",light)+nativeColors("DARK",dark),
  "apps/ui/web-host.js":browser(read("apps/ui/web-host.js"))
};
for(const night of [false,true]){
  const file="apps/android/app/src/main/res/values"+(night?"-night":"")+"/reeflat_theme.xml";
  outputs[file]=android(read(file),night);
}
for(const [file,contents] of Object.entries(outputs)){
  if(existsSync(path(file))&&read(file)===contents)continue;
  if(args[0]!=="--write")throw Error("Theme drift: "+file);
  writeFileSync(path(file),contents);
  console.log("Updated "+file);
}
console.log("Theme verified: 416 tokens per mode, "+iconNames.length+" icons, "+Object.keys(outputs).length+" projections");
