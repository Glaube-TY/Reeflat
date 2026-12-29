import {expect,test} from "nsh/test";
import {buttonPaint,contrast,controlColors,opaqueCanvas} from "./control-colors";
import {blend} from "./date-grid";
import {resolveTokens} from "./appearance";
import {light,dark} from "./kestrel";

test("短色码、透明度、承载底与相对亮度",()=>{
 expect(opaqueCanvas("#abc","#000000")).toBe("#aabbcc");
 expect(opaqueCanvas("#f008","#0000ff")).toBe("#880077");
 expect(opaqueCanvas("#0f08","#ffffff")).toBe("#77ff77");
 expect(contrast("#000","#ffffff")).toBe(21);
 expect(contrast("#fff0","#141416")).toBe(1);
 expect(blend("#abc","#fff",0.6)).toBe("#ccd6e0");
 expect(blend("#f008","#00f",1)).toBe("#880077");
 expect(blend("#f000","#1234",0.65)).toBe(opaqueCanvas("#1234","#ffffff"));
 expect(resolveTokens("light","light",{accent:"#f008"})["editor-caret-bg"]).toBe("#ff000016");
});

test("强调色勾选独立于主按钮配色，透明强调色与低对比前景安全配对",()=>{
 for(const tokens of [light,dark]){
  const fill=controlColors(tokens).accentFill;
  expect(fill).toEqual({background:tokens.accent,color:tokens["on-accent"]});
  expect(contrast(fill.color,fill.background)>=4.5).toBe(true);
 }
 for(const accent of ["#fff","#000","#ffff","#0008"]){
  const tokens=resolveTokens("light","light",{accent,"on-accent":accent});
  const {accentFill,surface}=controlColors(tokens);
  expect(accentFill.background).toBe(opaqueCanvas(accent,surface));
  expect(contrast(accentFill.color,accentFill.background)>=4.5).toBe(true);
 }
});

test("文字、图标与所有交互底色成对解析",()=>{
 for(const tokens of [light,dark]){
  const controls=controlColors(tokens);
  expect(controls.primary.active).toBe(tokens["button-primary-active-bg"]);
  expect(controls.primary.hover).toBe(tokens["button-primary-hover-bg"]);
  for(const variant of [undefined,"primary","danger","text","ghost","icon"] as const){
   for(const selected of [false,true])for(const blocked of [{},{disabled:true},{busy:true}]){
    const paint=buttonPaint(tokens,{variant,selected,...blocked});
    const inactive="busy" in blocked||"disabled" in blocked;
    expect(!paint.hover&&!paint.active).toBe(inactive);
    for(const background of [paint.background,paint.hover?.backgroundColor,paint.active?.backgroundColor]){
     if(!background)continue;
     expect(contrast(paint.color,opaqueCanvas(background,tokens.surface))>=4.5).toBe(true);
    }
   }
  }
  for(const tone of ["success","warning","danger","info","accent"] as const)
   expect(contrast(tokens[tone],tokens[(tone+"-soft") as keyof typeof light])>=4.5).toBe(true);
  expect(tokens["table-header-bg"]!==tokens["table-stripe-bg"]).toBe(true);
  for(const surface of [tokens.surface,tokens.canvas,tokens["surface-soft"],tokens["menu-bg"]]){
   for(const color of [tokens.text,tokens["text-muted"],tokens.accent,...tokens["color-palette"].split(" ")])
    expect(contrast(color,surface)>=4.5).toBe(true);
   expect(contrast(controls.focus,surface)>=3).toBe(true);
  }
  expect(contrast(controls.invalid,tokens["input-bg"])>=3).toBe(true);
  expect(contrast(controls.checked,tokens["button-primary-bg"])>=3).toBe(true);
  expect(contrast(controls.unchecked,tokens["switch-track-bg"])>=3).toBe(true);
 }
});

test("仅替换不安全的前景与缺失反馈，保留外观作者的合法配对",()=>{
 const tokens=resolveTokens("dark","dark",{"primary-bg":"#30766e",accent:"#8addce"});
 const primary=controlColors(tokens).primary;
 expect(tokens["primary-fg"]).toBe("#071527");
 expect(primary.background).toBe("#30766e");
 expect(primary.color).toBe("#ffffff");
 expect(new Set([primary.background,primary.hover,primary.active]).size).toBe(3);
 for(const surface of [primary.background,primary.hover,primary.active])expect(contrast(primary.color,surface)>=4.5).toBe(true);
 for(const background of ["#000","#fff"]){
  const extreme=controlColors(resolveTokens("light","light",{"primary-bg":background,"surface-soft":background}));
  expect(new Set([extreme.primary.background,extreme.primary.hover,extreme.primary.active]).size).toBe(3);
  expect(contrast(extreme.softPlaceholder,extreme.primary.background)>=4.5).toBe(true);
 }
 const custom=resolveTokens("light","dark",{"primary-bg":"#fff8","primary-fg":"#123","primary-hover":"#eee","primary-active":"#ccc"});
 expect(controlColors(custom).primary).toEqual({background:"#ffffff",color:"#123",hover:"#eeeeee",active:"#cccccc"});
});
