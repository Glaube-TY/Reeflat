import {expect,open,test} from "nsh/test";
import {noteDefaults,noteFields,noteTypography,preferenceChanges,validNotePreferences} from "../../plugins/notes/src/preferences";
import type {NotesSettingsSnapshot} from "../../plugins/notes/src/client";

test("笔记设置只接受声明的完整选项",()=>{
 expect(noteFields.length).toBe(7);
 expect(validNotePreferences(noteDefaults)).toBe(true);
 expect(noteTypography(noteDefaults)).toEqual({fontSize:undefined,lineHeight:1.8,readingWidth:780});
 for(const field of noteFields){
  expect(validNotePreferences({...noteDefaults,[field.key]:13})).toBe(false);
  for(const option of field.options??[])expect(validNotePreferences({...noteDefaults,[field.key]:option.value})).toBe(true);
 }
 expect(validNotePreferences({...noteDefaults,extra:true})).toBe(false);
});

test("连按合并保存，丢失回执后只核对已发布的选择",async()=>{
 let saved:NotesSettingsSnapshot={requestId:null,revision:0,values:noteDefaults},shown=noteDefaults,attempts=0;
 const changes=preferenceChanges({
  readSettings:async()=>saved,
  writeSettings:async(requestId,revision,values)=>{
   attempts++;saved={requestId,revision:revision+1,values};
   if(attempts===1)throw Error("unknown");
   return saved;
  }
 },async()=>String(attempts+1),values=>shown=values);
 await changes.refresh();
 const first=changes.change("font_size",14),second=changes.change("font_size",16);
 expect(shown.font_size).toBe(16);
 await Promise.allSettled([first,second]);
 expect(changes.blocked()).toBe(true);
 await changes.refresh();
 expect(await changes.reconcile()).toBeUndefined();
 expect(changes.blocked()).toBe(false);
 expect(attempts).toBe(1);expect(saved.values.font_size).toBe(16);
 await changes.change("reading_width",600);
 expect(attempts).toBe(2);expect(saved.revision).toBe(2);
});

async function openPreferences(sidebar=false){
 let ids=0;
 return open("./NotePreferencesWitness.tsx",{width:960,height:820,platform:"windows",host:{params:{sidebar},handlers:{
  command:(packet:unknown)=>JSON.stringify({ok:true,id:JSON.parse(String(packet)).id,result:"01000000-0000-7000-8000-"+String(++ids).padStart(12,"0")})
 }}});
}

test("只展开当前文档祖先，关闭标签计数不发新查询",async()=>{
 const app=await openPreferences(true);
 try{
  await app.waitFor("text:一级目录");
  expect(app.texts().includes("当前文档")).toBe(false);
  await app.press("id:笔记设置");await app.waitFor("label:自动定位当前文档");
  await app.press("label:自动定位当前文档");await app.waitFor("text:版本 1 查询 0");
  await app.press("id:关闭");await app.waitFor("text:当前文档");
  expect(app.texts().includes("下一级")).toBe(false);
  await app.press("id:标签");await app.waitFor("text:27");
  await app.press("id:笔记设置");await app.waitFor("label:标签旁显示文档数");
  await app.press("label:标签旁显示文档数");await app.waitFor("text:版本 2 查询 1");
  await app.press("id:关闭");await app.waitFor("text:观测");
  expect(app.texts().includes("27")).toBe(false);
  expect(app.texts().includes("版本 2 查询 1")).toBe(true);
 }finally{app.dispose();}
});

test("笔记设置七项即时生效且保留正文光标、撤销和状态",async()=>{
 const app=await openPreferences();
 async function inspect(value:string){
  await app.host.send("report","");
  expect(app.texts().find(text=>text.includes("|"))).toBe(value);
 }
 try{
  await app.host.send("focus","");await app.keyboard.press("end");await app.type("id:markdown-input","x");
  await inspect("1|1|Ax|2|2|false|root|root|child");
  await app.press("id:偏好");await app.waitFor("id:note-settings");
  let version=0;
  for(const [title,choice] of [["自动定位当前文档"],["标签旁显示文档数"],["正文字号","18 磅"],["行距","宽松"],["阅读宽度","窄"],["显示字符数"],["新建到当前文档所在目录"]]){
   await app.press("label:"+title);
   if(choice){await app.waitFor("label:"+choice);await app.press("label:"+choice);}
   await app.waitFor("text:版本 "+ ++version);
  }
  await app.keyboard.press("escape");await app.waitUntil(()=>!app.shows("id:note-settings"));
  expect(app.texts().includes("双链 · 已保存")).toBe(true);
  expect(app.texts().some(value=>value.startsWith("字符 "))).toBe(false);
  await inspect("1|1|Ax|2|2|false|sibling|root|child");
  await app.host.send("focus","");await app.keyboard.press("mod+z");
  await inspect("1|2|A|1|1|false|sibling|root|child");
  await app.keyboard.press("mod+shift+z");
  await inspect("1|3|Ax|2|2|false|sibling|root|child");
 }finally{app.dispose();}
});
