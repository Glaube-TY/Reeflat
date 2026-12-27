import {expect,test} from "nsh/test";
import {themeDirectory} from "./theme-resources";
import {themeSession,type ThemePackage} from "./appearance";
import {localMode,opaqueCanvas} from "./native-appearance";

const row={key:"A",context:"space",installationId:"one",revision:1,installed:true,registered:true,enabled:true};
const answer=(...items:typeof row[])=>({ok:true,result:{items}});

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

test("窗口颜色仅输出不透明 RGB，CSS 末尾透明度按底层合成",()=>{
 expect(localMode("invalid")).toBe("system");
 expect(opaqueCanvas("#fc0","#111317")).toBe("#ffcc00");
 expect(opaqueCanvas("#0000","#111317")).toBe("#111317");
 expect(opaqueCanvas("#ff000080","#0000ff")).toBe("#80007f");
 expect(opaqueCanvas("#fff8","#000000")).toBe("#888888");
 expect(opaqueCanvas("url(x)","#111317")).toBe("#111317");
 expect(opaqueCanvas("#0008","unknown")).toBe("#f2f3f5");
});
