import {expect,open,test} from "nsh/test";
import {initialLayout} from "./workbench";
import {geometry} from "./layout";
import {resourceIdentity,resourcePictures} from "./resource-icons";

test("画布取消不写，释放保留末帧，单批确认，冲突后回读且不重挂",async()=>{
 const calls:string[]=[];
 const count=(name:string)=>calls.filter(operation=>operation===name).length;
 const surface={moduleKey:"calendar",viewKey:"main",workspaceId:"w",panelId:"p",surfaceId:"p",sessionId:"session",generation:1,trustedBuiltin:true,readOnly:false,mount:"desktop",contentRevision:1};
 let layout={...initialLayout(0,.42,.42),x:.23,y:.2},revision=1;
 let confirm!:()=>void;
 const gate=new Promise<void>(resolve=>confirm=resolve);
 const app=await open("./CanvasInteractionWitness.tsx",{width:1280,height:800,platform:"windows",host:{handlers:{
  command:async(packet:unknown)=>{
   const {operationId:op,id,input}=JSON.parse(String(packet));
   calls.push(op);
   let result:unknown={items:[],totalCount:0,nextCursor:null,unreadCount:0};
   if(op==="platform.views.open"||op==="platform.views.describe")result=surface;
   if(op.startsWith("platform.events."))result={subscriptionId:"stream",sequence:0,kind:op.endsWith("subscribe")?"snapshot":"idle",value:[]};
   if(op==="platform.workspaces.layout.read")result={layout,layoutState:"p"+revision};
   if(op==="platform.workspaces.layout.batch"){
    expect(input.updates.length).toBe(1);
    expect(input.updates[0].layoutState).toBe("p"+revision);
    if(revision===2){
     layout={...layout,width:.35};revision++;
     return JSON.stringify({id,ok:false,code:"conflict"});
    }
    await gate;
    layout={...layout,...geometry(input.updates[0])};
    result={p:"p"+ ++revision};
   }
   return JSON.stringify({ok:true,id,result});
  }
 }}});
 try{
  const mask=()=>app.layout("id:layout-mask")!;
  const batches=()=>count("platform.workspaces.layout.batch");
  await app.waitFor("id:layout-mask");
  const panelBounds=app.layout("id:panel-frame-p")!;
  expect([mask().width,mask().height]).toEqual([panelBounds.width-8,panelBounds.height-8]);
  await app.press("id:layout-mask");
  const before=mask().width;
  await app.wheel("id:layout-mask",{x:82,y:120});
  expect([mask().width,batches()]).toEqual([before,0]);
  const start={type:"down",target:"id:resize-right",position:{x:15,y:15}} as const;
  const move=(x:number)=>({type:"move" as const,position:{x:x+15,y:15}});
  await app.touch([{id:1,actions:[start,move(12),{type:"cancel"}]}]);
  await app.touch([{id:2,actions:[start,{type:"up"}]}]);
  expect([mask().width,batches()]).toEqual([before,0]);
  await app.keyboard.press("tab");
  await app.touch([{id:5,actions:[start,move(24)]}]);
  await app.waitUntil(()=>mask().width>before+20);
  await app.touch([{id:5,actions:[move(-24)]}]);
  await app.waitUntil(()=>mask().width<before-20);
  await app.keyboard.press("escape");
  await app.waitUntil(()=>mask().width===before);
  expect(batches()).toBe(0);
  await app.touch([{id:5,actions:[move(40),{type:"up"}]}]);
  expect([mask().width,batches()]).toEqual([before,0]);
  await app.touch([{id:3,actions:[start,move(10),move(32)]}]);
  await app.waitUntil(()=>Math.abs(mask().width-before-32)<2);
  expect(batches()).toBe(0);
  const release=app.touch([{id:3,actions:[{type:"up"}]}]);
  await app.waitUntil(()=>batches()===1);
  expect(Math.abs(mask().width-before-32)<2).toBe(true);
  confirm();await release;
  await app.waitUntil(()=>revision===2);
  expect(Math.abs(mask().width-before-32)<2).toBe(true);
  await app.touch([{id:4,actions:[start,move(20),{type:"up"}]}]);
  await app.waitUntil(()=>count("platform.workspaces.layout.read")===2&&mask().width<before);
  expect([batches(),count("platform.views.open"),count("platform.views.close")]).toEqual([2,1,0]);
 }finally{confirm();app.dispose();}
});

test("相同首选位置按成员顺序排开，互换预览可取消，提交及撤销各写一批",async()=>{
 const writes:{panelId:string;x:number}[][]=[];
 const app=await open("./CanvasInteractionWitness.tsx",{width:1000,height:640,platform:"windows",host:{params:{pair:true},handlers:{
  command:(packet:unknown)=>{
   const {operationId:op,id,input}=JSON.parse(String(packet));
   const result=op==="platform.workspaces.layout.read"?{layout:initialLayout(0,1,1),layoutState:input.panelId}:
    op==="platform.workspaces.layout.batch"?{p:"next-p",q:"next-q"}:{};
   if(op==="platform.workspaces.layout.batch")writes.push(input.updates);
   return JSON.stringify({id,ok:op!=="platform.views.open",code:"view_unavailable",result});
  }
 }}});
 try{
  const left="id:layout-mask >> nth=0",right="id:layout-mask >> nth=1";
  await app.waitFor(right);
  const first=app.layout(left)!.x,second=app.layout(right)!.x;
  expect(second-first).toBe(500);
  const drag=(id:number)=>app.touch([{id,actions:[{type:"down",target:left,position:{x:90,y:160}},{type:"move",position:{x:690,y:170}}]}]);
  await drag(1);
  await app.waitFor("text:Swap positions");
  expect(app.layout("id:canvas-destination")!.x).toBe(500);
  await app.keyboard.press("escape");
  await app.touch([{id:1,actions:[{type:"up"}]}]);
  expect([app.shows("id:canvas-destination"),writes.length,app.layout(left)!.x]).toEqual([false,0,first]);
  await drag(2);
  await app.waitFor("text:Swap positions");
  await app.touch([{id:2,actions:[{type:"up"}]}]);
  await app.waitUntil(()=>app.layout(left)?.x===second);
  expect(writes.length).toBe(1);
  expect(writes[0].map(row=>[row.panelId,row.x])).toEqual([["p",.5],["q",0]]);
  await app.press("id:Undo");
  await app.waitUntil(()=>app.layout(left)?.x===first);
  await app.press("id:Redo");
  await app.waitUntil(()=>app.layout(left)?.x===second);
  expect(writes.length).toBe(3);
 }finally{app.dispose();}
});

test("十七个组件单页同时可见，无翻页，无布局写入",async()=>{
 const seen=new Set<string>(),writes:string[]=[];
 const app=await open("./CanvasInteractionWitness.tsx",{width:1230,height:660,platform:"windows",host:{params:{many:true},handlers:{
  command:(packet:unknown)=>{
   const {operationId:op,id,input}=JSON.parse(String(packet));
   if(op.endsWith("layout.read"))seen.add(input.panelId);
   if(op.endsWith("layout.batch")||op.endsWith("layout.write"))writes.push(op);
   const result={layout:initialLayout(0,1,1),layoutState:input.panelId};
   return JSON.stringify({id,ok:op!=="platform.views.open",code:"view_unavailable",result});
  }
 }}});
 try{
  await app.waitUntil(()=>seen.size===17);
  await app.waitFor("id:panel-frame-16");
  expect(app.shows("id:Next page")).toBe(false);
  for(const id of seen){
   const box=app.layout("id:panel-frame-"+id)!;
   expect(box.width>=40&&box.height>=40&&box.x+box.width<=1231&&box.y+box.height<=661).toBe(true);
  }
  const positions=()=>[...seen].map(id=>app.layout("id:panel-frame-"+id));
  const before=positions();
  await app.host.send("narrow",true);
  await app.waitFor("id:manage-hidden");
  await app.press("id:manage-hidden");
  await app.waitFor("id:canvas-management");
  await app.press("id:Locate >> nth=0");
  await app.waitUntil(()=>!app.shows("id:canvas-management"));
  await app.host.send("narrow",false);
  await app.waitUntil(()=>!app.shows("id:manage-hidden"));
  expect(positions()).toEqual(before);
  expect(writes).toEqual([]);
 }finally{app.dispose();}
});

test("满板点击、拖入、复制全部先拒绝，无分配、成员、布局写入",async()=>{
 const writes:string[]=[];
 const app=await open("./CanvasInteractionWitness.tsx",{width:1000,height:640,platform:"windows",host:{handlers:{
  ready:true,
  command:(packet:unknown)=>{
   const {id,operationId:op}=JSON.parse(String(packet));
   if(op==="identity.allocate"||op.endsWith("layout.write")||op.endsWith("layout.batch"))writes.push(op);
   return JSON.stringify({id,ok:op.endsWith("layout.read"),result:{layout:initialLayout(0,1,1),layoutState:"full"}});
  }
 }}});
 const refused=async()=>{
  await app.waitFor("id:canvas-management");
  expect(app.shows("text:No room. Shrink a component or create a workspace.")).toBe(true);
  await app.press("id:Edit workbench");
  expect([app.host.posts(),writes]).toEqual([[],[]]);
 };
 try{
  await app.waitFor("id:panel-frame-p");
  for(const drag of [false,true]){
   await app.press("id:Add components");
   await app.press("label:Calendar");
   await app.waitFor("label:Month");
   if(drag)await app.touch([{id:1,actions:[{type:"down",target:"label:Month",position:{x:18,y:15}},{type:"move",position:{x:70,y:360}},{type:"up"}]}]);
   else await app.press("label:Month");
   await refused();
  }
  await app.rightClick("id:layout-mask");
  await app.press("text:Duplicate panel");
  await refused();
 }finally{app.dispose();}
});

test("资源列表换位与改宽不重挂条目，修订和权限切换重新取图",async()=>{
 const app=await open("./CanvasInteractionWitness.tsx",{width:1000,height:600,platform:"windows",host:{params:{icons:true},handlers:{ready:true}}});
 try{
  const reads=()=>app.host.posts().length;
  await app.waitUntil(()=>reads()===2);
  const before=app.layout("label:Alpha")!.x;
  await app.host.send("reverse");
  await app.setViewport(900,600);
  expect(app.layout("label:Alpha")!.x>before).toBe(true);
  expect(reads()).toBe(2);
  await app.host.send("revision","2");
  await app.waitUntil(()=>reads()===4);
  await app.host.send("access");
  await app.waitUntil(()=>reads()===6);
 }finally{app.dispose();}
});

test("资源滚动只加载新入视口的行，撤权后丢弃可见行身份",async()=>{
 const app=await open("./CanvasInteractionWitness.tsx",{width:320,height:280,platform:"windows",host:{params:{icons:true,scroll:true},handlers:{ready:true}}});
 try{
  const reads=(id:string)=>app.host.posts().filter(post=>(post.data as {id:string}).id===id).length;
  await app.waitUntil(()=>reads("8")===1);
  expect([reads("0"),reads("18")]).toEqual([1,0]);
  await app.scroll("label:Files",540);
  await app.waitUntil(()=>reads("18")===1);
  expect(reads("8")).toBe(1);
  await app.scroll("label:Files",-540);
  await app.waitUntil(()=>reads("0")===2);
  expect(reads("8")).toBe(1);
  await app.host.send("access");
  await app.waitUntil(()=>reads("8")===2);
  expect(reads("0")).toBe(3);
 }finally{app.dispose();}
});

test("图标按物理像素档保旧图，拒绝逆序与跨域回写，缓存命中同步复用，失败可重试",async()=>{
 const pictures=resourcePictures(),seen:(string|null)[]=[];
 const request=pictures.bind(source=>seen.push(source));
 const row={id:"a",title:"File",kind:"file"} as const;
 const first=resourceIdentity("one",row),second=resourceIdentity("two",row);
 const png=(suffix:string)=>({pngBase64:"iVBORw0KGgo"+suffix});
 const image=(suffix:string)=>"data:image/png;base64,"+png(suffix).pngBase64;
 const settle=()=>new Promise<void>(resolve=>setTimeout(resolve,0));
 let release!:(source:unknown)=>void;
 const slow=()=>new Promise<unknown>(resolve=>release=resolve);
 request(first,32,async()=>png("A"));await settle();
 request(first,48,slow);await settle();
 expect(seen).toEqual([image("A")]);
 request(first,64,async()=>png("B"));await settle();
 release(png("C"));await settle();
 expect(seen).toEqual([image("A"),image("B")]);
 let reads=0;
 request(first,32,async()=>{reads++;return null;});
 expect([seen.at(-1),reads]).toEqual([image("A"),0]);
 request(first,96,slow);await settle();
 pictures.retain(new Set([second]));
 request(second,96,async()=>{throw Error("unavailable");});
 expect(seen.at(-1)).toBe(null);
 release(png("D"));await settle();
 expect(pictures.peek(first,96)).toBe(null);
 expect(seen.at(-1)).toBe(null);
 request(second,96,async()=>png("E"));await settle();
 expect(seen.at(-1)).toBe(image("E"));
 request(second,128,slow);await settle();
 request(second,192,async()=>{reads++;return png("F");});
 pictures.retain(new Set());
 release(png("G"));await settle();
 expect([seen.at(-1),reads]).toEqual([image("E"),0]);
 expect(pictures.peek(second,96)).toBe(null);
});
