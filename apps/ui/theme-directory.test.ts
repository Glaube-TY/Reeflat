import {expect,test} from "nsh/test";
import {installedTheme,themeDirectory} from "./theme-resources";
import {icons} from "./icons";
import {themeSession,type ThemePackage} from "./appearance";
import {localMode,opaqueCanvas} from "./native-appearance";

const row={key:"A",context:"space",installationId:"one",revision:1,installed:true,registered:true,enabled:true};
const answer=(...items:typeof row[])=>({ok:true,result:{items}});

test("图标按实际访问分片读取，相同摘要跨路径共享，累计超过四 MiB",async()=>{
 const mapped={"reeflat-add":"a.png","reeflat-close":"alias.png","reeflat-bell":"a.png","reeflat-api":"b.png","reeflat-bold":"c.png","reeflat-bookmark":"d.png","reeflat-account":"unused.png"};
 const streams=new Map<string,number>();
 const totalBytes=1024*1024+1;
 const reads:string[]=[];
 const installed=installedTheme({...row,appearance:{resources:Object.values(mapped),icons:mapped}},async(_,input)=>{
  const path=String(input.path),offset=Number(input.offset),length=Number(input.length);
  const sha256=path[0].repeat(64);
  reads.push(path);
  if(!length)return {ok:true,result:{mime:"image/png",base64:"",totalBytes,sha256}};
  expect(length).toBe(192*1024);
  expect(offset).toBe(streams.get(sha256)??0);
  const count=Math.min(totalBytes-offset,length);
  streams.set(sha256,offset+count);
  const header=offset?"":"\x89PNG\r\n\x1a\n";
  const base64=btoa(header+path[0].repeat(count-header.length));
  return {ok:true,result:{mime:"image/png",base64,totalBytes,sha256}};
 });
 const mounted=await installed.load();
 expect(streams.size).toBe(0);
 const used=["reeflat-add","reeflat-close","reeflat-bell","reeflat-api","reeflat-bold","reeflat-bookmark"] as const;
 for(const name of used)void mounted.icons![name];
 for(let step=0;step<48;step++)await Promise.resolve();
 expect(streams.size).toBe(4);
 expect([...streams.values()]).toEqual([totalBytes,totalBytes,totalBytes,totalBytes]);
 expect(reads.includes("unused.png")).toBe(false);
 expect(reads.filter(path=>path==="alias.png").length).toBe(1);
 expect(mounted.icons!["reeflat-add"]===mounted.icons!["reeflat-close"]).toBe(true);
 for(const name of used)expect(mounted.icons![name]?.url.length).toBe(Math.ceil(totalBytes/3)*4+"data:image/png;base64,".length);
});

test("图标跨分片发生撤权或摘要变化时撤下整套映射",async()=>{
 for(const reason of ["forbidden","changed"]){
  const installed=installedTheme({...row,appearance:{resources:["add.png"],icons:{"reeflat-add":"add.png"}}},async(_,input)=>{
   if(input.length&&reason==="forbidden")return {ok:false,code:reason};
   return {ok:true,result:{mime:"image/png",base64:input.length?"iVBORw0KGgo=":"",totalBytes:8,sha256:(input.length?"b":"a").repeat(64)}};
  });
  const snapshots:Parameters<Parameters<typeof themeSession>[0]>[0][]=[];
  await themeSession(snapshot=>snapshots.push(snapshot))(row.key,[installed],"light","light",false);
  expect(snapshots[0].resolved).toBe(row.key);
  expect(snapshots[0].icons["reeflat-add"]).toEqual(icons["reeflat-add"]);
  for(let step=0;step<16;step++)await Promise.resolve();
  expect(snapshots.at(-1)?.resolved).toBe("kestrel-web");
  expect(snapshots[0].icons["reeflat-add"]).toEqual(icons["reeflat-add"]);
 }
});

test("目录 A→B→A 旧页不得复活，同键更新与禁用立即撤下旧包",async()=>{
 const pending:((response:ReturnType<typeof answer>)=>void)[]=[];
 let rows:ThemePackage[]=[];
 const refresh=themeDirectory(next=>rows=next,()=>new Promise(resolve=>pending.push(resolve)));
 const first=refresh("space","A","1",true);
 const second=refresh("space","B","1",true);
 const last=refresh("space","A","1",true);
 pending[2](answer({...row,revision:2}));
 await last;
 pending[1](answer({...row,key:"B"}));
 pending[0](answer(row));
 await Promise.all([first,second]);
 expect(rows[0].revision).toBe("2");
 await refresh("space","A","1",true,false);
 await refresh("space","A","1",true);
 expect(pending.length).toBe(3);
 const upgrade=refresh("space","A","2",true);
 expect(rows.length).toBe(0);
 pending[3](answer({...row,installationId:"two",revision:3}));
 await upgrade;
 expect(rows[0].installationId).toBe("two");
 const disabled=refresh("space","A","3",true);
 pending[4](answer({...row,enabled:false,revision:4}));
 await disabled;
 const installed:string[]=[];
 await themeSession(snapshot=>installed.push(snapshot.installation??"none"))("A",rows,"system","light",false);
 expect(installed).toEqual(["none"]);
 await refresh("space","A","4",false);
 expect(rows.length).toBe(0);
});

test("隐藏时停止翻页，跨空间响应和临时失败不阻断重读",async()=>{
 let requests=0,accepted=0;
 const refresh=themeDirectory(rows=>accepted+=rows.length,async()=>{
  requests++;
  if(requests===1)return {ok:true,result:{items:[row],nextCursor:"page2"}};
  if(requests===2)throw Error("unavailable");
  return requests===3?answer({...row,context:"other"}):answer(row);
 });
 const initial=refresh("space","A","1",true);
 await refresh("space","A","1",true,false);
 await initial;
 expect(requests).toBe(1);
 for(let i=0;i<4;i++)await refresh("space","A","1",true);
 expect(accepted).toBe(1);
 expect(requests).toBe(4);
});

test("同代换肤只发布已就绪的颜色与图标，目录撤权同步失效",async()=>{
 let requests=0,rows:ThemePackage[]=[];
 const pages:string[][]=[];
 const refresh=themeDirectory(next=>{rows=next;pages.push(next.map(theme=>theme.key));},async()=>{
  requests++;
  return answer(row,{...row,key:"B",installationId:"two"});
 });
 await refresh("space","A","1",true);
 let complete!:(assets:{style:{accent:string}})=>void;
 const packages=rows.map(theme=>({...theme,load:()=>theme.key==="A"?Promise.resolve({style:{accent:"#123456"}}):new Promise<{style:{accent:string}}>(resolve=>complete=resolve)}));
 const colors:string[]=[];
 const apply=themeSession(snapshot=>colors.push(snapshot.tokens.accent));
 await apply("A",packages,"light","light",false);
 await refresh("space","B","1",true);
 const delayed=apply("B",packages,"light","light",false);
 expect(requests).toBe(1);
 expect(pages).toEqual([["A","B"]]);
 expect(colors).toEqual(["#123456"]);
 complete({style:{accent:"#456789"}});
 await delayed;
 expect(colors).toEqual(["#123456","#456789"]);
 const cancelled=apply("B",packages,"dark","light",false);
 void refresh("space","B","1",false,false);
 void apply("B",rows,"dark","light",true);
 expect(colors.at(-1)).toBe("#88bfff");
 complete({style:{accent:"#789abc"}});
 await cancelled;
 expect(colors).toEqual(["#123456","#456789","#88bfff"]);
});

test("窗口颜色仅输出不透明 RGB，CSS 末尾透明度按底层合成",()=>{
 expect(localMode("invalid")).toBe("system");
 expect(opaqueCanvas("#fc0","#111317")).toBe("#ffcc00");
 expect(opaqueCanvas("#0000","#111317")).toBe("#111317");
 expect(opaqueCanvas("#ff000080","#0000ff")).toBe("#80007f");
 expect(opaqueCanvas("#fff8","#000000")).toBe("#888888");
 expect(opaqueCanvas("url(x)","#111317")).toBe("#111317");
 expect(opaqueCanvas("#0008","unknown")).toBe("#f5f5f7");
});
