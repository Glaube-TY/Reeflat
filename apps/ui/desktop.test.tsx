import {expect,open,test} from "nsh/test";
import {sidebarBindings,type Sidebar,dragSession,layoutJournal,menuGroups,verifyBaseline,workbenchReceiver,type Workbench,permits,readPlugins,initialLayout,panelInitialLayout,duplicateLayout,placedLayout,type Plugin} from "./workbench";
import {panelMinimum,normalizedMinimum,canvasMinimum,placePanel,solveCanvas,overlaps,canvasPoint,moveLayout,resizeDirections,resizeLayout,tilePanels} from "./layout";
import {light,dark} from "./kestrel";
import {badgeColors} from "./notification-feed";

test("几何拖动只预览，松手一次提交，撤销重做遇到失败仍保留原记录",async()=>{
 const history=layoutJournal<number>(),saved:number[]=[];
 const write=async(value:number)=>{saved.push(value);};
 const session=dragSession<number>(next=>history.apply(0,next,write));
 session.preview(1);session.cancel();await session.release();
 session.preview(2);session.preview(3);
 expect(saved).toEqual([]);
 await session.release();await session.release();
 expect(saved).toEqual([3]);
 let conflict=false;
 try{await history.replay(3,false,async()=>{throw Error("conflict");});}catch{conflict=true;}
 expect(conflict).toBe(true);
 await history.replay(3,false,write);await history.replay(0,true,write);
 expect(saved).toEqual([3,0,3]);
});
test("八向越界缩放在第一次接触邻接边时截停，禁用磁吸仍不穿透",()=>{
 const origin={...initialLayout(0,.2,.2),x:.4,y:.4};
 for(const direction of resizeDirections){
  const key=direction.toLowerCase(),dx=key.includes("left")?-1:key.includes("right")?1:0,dy=key.includes("top")?-1:key.includes("bottom")?1:0;
  const blocker={...origin,x:.4+.25*dx,y:.4+.25*dy};
  for(const aspect of [true,false])for(const snap of [true,false]){
   const {layout}=resizeLayout(origin,direction,dx,dy,[blocker],snap,aspect,normalizedMinimum({width:400,height:400}));
   expect(overlaps(layout,blocker)).toBe(false);
   if(dx)expect(Math.abs(layout.width-.25)<1e-8).toBe(true);
   if(dy)expect(Math.abs(layout.height-.25)<1e-8).toBe(true);
  }
 }
});
test("合法空位、锁定、首选位置冲突排开、真实坐标与拖移贴齐",()=>{
 const source={...initialLayout(0,.3,.5),x:0,y:0};
 const target={...source,x:.4};
 const moved=moveLayout(source,.16,0,[target],false);
 expect(Math.abs(moved.layout.x-.1)<1e-8).toBe(true);
 expect(overlaps(moved.layout,target)).toBe(false);
 const full={...source,width:1,height:1,locked:true};
 const size={width:940,height:750};
 expect(placePanel(source,[full],size)).toBe(undefined);
 const copy=placePanel(duplicateLayout(source),[source],size)!;
 expect(overlaps(source,copy)).toBe(false);
 const area={pagePosition:{x:262,y:36},bounds:{size:{width:940,height:750}}};
 expect(canvasPoint({x:732,y:411},area)).toEqual({x:.5,y:.5});
 expect(canvasPoint({x:260,y:411},area)).toBe(undefined);
});
test("新增只缩新件，40 点空隙可用，差一点即拒绝且保留锁定件",()=>{
 const area={width:400,height:400};
 const panel={...initialLayout(0,.3,.5),x:0,y:0};
 const fixed={...panel,width:.9,height:1,locked:true};
 const snapshot={...fixed};
 const narrow=placePanel(panel,[fixed],area)!;
 expect(Math.abs(narrow.width*area.width-40)<1e-8).toBe(true);
 expect(overlaps(narrow,fixed)).toBe(false);
 expect(placePanel(panel,[fixed],{width:399,height:400})).toBe(undefined);
 expect(placePanel(panel,[fixed],area,{minWidth:41})).toBe(undefined);
 expect(placePanel(panel,[],{width:39,height:400})).toBe(undefined);
 expect(moveLayout(fixed,1,0).layout).toEqual(snapshot);
 expect(resizeLayout(fixed,"right",-.4,0,[],false,false,normalizedMinimum(area)).layout).toEqual(snapshot);
 expect(tilePanels([{panelId:"locked",geometry:fixed}],area)).toBe(null);
 expect(fixed).toEqual(snapshot);
});
test("40×40 微组件按净画布独立换算两轴，声明只提高合法下限",()=>{
 const area={width:4000,height:2000},limit=normalizedMinimum(area);
 expect(limit).toEqual({width:.01,height:.02});
 expect(normalizedMinimum({width:20,height:0})).toEqual({width:1,height:1});
 expect(panelMinimum({minWidth:Infinity,minHeight:-1})).toEqual({width:40,height:40});
 const view={minWidth:96,minHeight:12};
 expect(panelMinimum(view)).toEqual({width:96,height:40});
 const base=initialLayout(0,.5,.25);
 const micro=resizeLayout(base,"bottomRight",-2,-2,[],true,false,limit).layout;
 const moved=moveLayout(micro,.2,.3).layout;
 expect(Math.abs(moved.width*area.width-40)<1e-8&&Math.abs(moved.height*area.height-40)<1e-8).toBe(true);
 expect(canvasMinimum([{panelId:"micro",geometry:moved}])).toEqual(area);
 const custom=resizeLayout(base,"bottomRight",-2,-2,[],false,true,normalizedMinimum(area,view)).layout;
 expect(Math.abs(custom.height*area.height-40)<1e-8&&Math.abs(custom.width/custom.height-2)<1e-8).toBe(true);
});
test("单页完整几何决定钳制尺寸，窄屏受限投影从不回写",()=>{
 const rows=Array.from({length:15},(_,index)=>({panelId:String(index),geometry:{...initialLayout(0,1,1),viewConfigJson:String(index)}}));
 const area={width:1400,height:1000};
 const full=solveCanvas(rows,area);
 expect(full.constrained).toBe(false);
 expect(full.minimum).toEqual({width:160,height:160});
 expect(full.boxes.map(box=>box?.viewConfigJson)).toEqual(rows.map(row=>row.panelId));
 const resolved=rows.map((row,index)=>({...row,geometry:full.boxes[index]!}));
 const original=JSON.stringify(resolved);
 for(const [width,height,visible] of [[160,160,15],[80,320,15],[80,160,8],[39,160,0]]){
  const result=solveCanvas(resolved,{width,height});
  expect(result.minimum).toEqual(full.minimum);
  expect(result.constrained).toBe(width<160);
  expect(result.boxes.filter(Boolean).length).toBe(visible);
  for(const [index,box] of result.boxes.entries()){
   if(!box)continue;
   expect(box.width*width>=40-1e-8&&box.height*height>=40-1e-8).toBe(true);
   expect(result.boxes.slice(index+1).some(other=>!!other&&overlaps(box,other))).toBe(false);
  }
 }
 expect(solveCanvas(resolved,area)).toEqual(full);
 expect(JSON.stringify(resolved)).toBe(original);
 const locked=rows.map((row,index)=>({...row,geometry:{...row.geometry,locked:index===1}}));
 const blocked=solveCanvas(locked,area);
 expect(blocked.boxes.filter(Boolean)).toEqual([locked[1].geometry]);
 expect(solveCanvas(rows.slice(0,1),area).minimum).toEqual({width:40,height:40});
});
test("八向缩放边界、磁吸阈值、等比缩放、平铺与菜单权限分流",()=>{
 const panel=initialLayout(0,.5,.25);
 const limit=normalizedMinimum({width:1088,height:766});
 const copy=duplicateLayout({...panel,locked:true});
 expect(copy).toEqual(panel);
 expect(placedLayout(panel,{x:1,y:-1})).toEqual({...panel,x:.5,y:0});
 for(const direction of resizeDirections){
  for(const distance of [-2,2]){
   const next=resizeLayout(panel,direction,distance,distance,[],false,false,limit).layout;
   expect(next.x>=0&&next.y>=0&&next.width>=limit.width&&next.height>=limit.height&&next.x+next.width<=1&&next.y+next.height<=1).toBe(true);
  }
 }
 const next=resizeLayout(panel,"bottomRight",.04,.01,[],false,true,limit).layout;
 expect(Math.abs(next.width/next.height-2)<.00001).toBe(true);
 expect(moveLayout(panel,-.053,0).layout.x).toBe(0);
 expect(moveLayout(panel,-.051,0).layout.x>0).toBe(true);
 expect(tilePanels([{panelId:"p",geometry:panel}],{width:1088,height:766})?.[0].geometry).toEqual({x:0,y:0,width:1,height:1});
 for(const source of ["sidebar","panel","canvas"] as const)expect(menuGroups(source,1)).toEqual({workbench:true,more:true});
 expect(menuGroups("button",1)).toEqual({workbench:false,more:false});
});
test("侧栏串行写入，键盘连调保留末次，其他侧栏冲突只重试一次",async()=>{
 let snapshot:Sidebar={state:"0",widths:{}},inFlight=0,peak=0,conflicts=0,shown=0;
 const widths:number[]=[];
 const bind=sidebarBindings(async change=>{
  if(!change)return snapshot;
  peak=Math.max(peak,++inFlight);
  await Promise.resolve();
  inFlight--;
  if(change.state!==snapshot.state){conflicts++;throw Error("conflict");}
  widths.push(change.width);
  snapshot={state:String(widths.length),widths:{...snapshot.widths,[change.key]:change.width}};
  return snapshot;
 });
 const desktop=bind("workspace-sidebar",192,width=>shown=width),notes=bind("notes-sidebar",244,()=>{});
 await Promise.all([desktop.ready,notes.ready]);
 await Promise.all([notes.commit(254),desktop.commit(202),desktop.commit(212),desktop.commit(222)]);
 expect([widths,peak,conflicts,shown]).toEqual([[254,222],1,1,222]);
 const first=desktop.commit(232);
 await Promise.resolve();
 await Promise.all([first,desktop.commit(242),desktop.commit(252)]);
 expect([widths,shown]).toEqual([[254,222,232,252],252]);
 snapshot={state:"other",widths:{...snapshot.widths,"workspace-sidebar":282}};
 let denied=false;
 try{await desktop.commit(262);}catch{denied=true;}
 expect([denied,shown,conflicts,widths.length]).toEqual([true,282,2,4]);
 await desktop.commit(292);
 expect([shown,widths.at(-1),snapshot.widths["notes-sidebar"]]).toEqual([292,292,254]);
});
test("跨端首次打开面板采用声明尺寸而不覆盖已有本机布局",()=>{
 const view={preferredWidth:.75,preferredHeight:.88};
 const first=panelInitialLayout(0,null,view);
 expect(first.width).toBe(.75);
 expect(first.height).toBe(.88);
 expect(first.y+first.height<=1).toBe(true);
 const custom={...initialLayout(2,.42,.24),locked:true};
 expect(panelInitialLayout(2,custom,view)).toEqual(custom);
 expect(panelInitialLayout(0,null)).toEqual(initialLayout(0));
});
test("组件选择器按游标读取插件，过滤不可用和非桌面组件并限制实例数",async()=>{
 const names={zh:"组件",en:"Component"};
 const plugin:Plugin={key:"example",name:names,installed:true,bundled:true,enabled:true,trustedBuiltin:true,registered:true,views:[
  {key:"one",hosts:["desktopCanvas"],title:names,maxInstances:1},{key:"two",hosts:["mobilePage"],title:names}]};
 const calls:object[]=[];
 const result=await readPlugins(async<T,>(name:string,input:object={})=>{
  calls.push({name,input});
  return (calls.length===1?{items:[{...plugin,enabled:false}],nextCursor:"two"}:{items:[plugin]}) as T;
 });
 expect(calls).toEqual([{name:"platform.plugins.list",input:{kind:"plugin",limit:16,surfaces:true}},{name:"platform.plugins.list",input:{kind:"plugin",limit:16,surfaces:true,cursor:"two"}}]);
 expect(result.length).toBe(1);expect(result[0].views.length).toBe(1);
 expect(permits(result[0],result[0].views[0],[{moduleKey:"example",viewKey:"one",panelId:"a",workspaceId:"w"}])).toBe(false);
});
test("翻组保留焦点，跨组移动拒绝旧切点和同名异域目标",()=>{
 const panel={workspaceId:"start",panelId:"p",moduleKey:"example",viewKey:"one"};
 const board:Workbench={context:"same",state:"a",selectionState:"s",preferences:{id:null,revision:1,globalThemeKey:"k",panelHeadersVisible:true,workspaceSidebarVisible:true},
  activeWorkspaceId:"start",panelWorkspace:"start",workspaces:[{id:"start",name:"A"}],panels:[panel],nextCursor:"ticket"};
 const receiver=workbenchReceiver(board);
 const second={...board,leftId:"start",workspaces:[{id:"next",name:"B"}],previousCursor:"prior"};
 const ticket=receiver.begin();
 expect(receiver.accept(second,ticket)).toBe(true);
 receiver.accept({...board},ticket,true);
 expect(receiver.current().workspaces[0].id).toBe("next");
 const plugin:Plugin={key:"example",name:{zh:"工具",en:"Tool"},installed:true,bundled:true,enabled:true,trustedBuiltin:true,registered:true,
  views:[{key:"one",hosts:["desktopCanvas"],title:{zh:"组件",en:"Panel"}}]};
 const move={action:"movePanel",...panel,fromWorkspaceId:"start",workspaceId:"next"};
 const allowed=(destination:Workbench)=>{
  try{verifyBaseline(board,destination,"change",move,[plugin]);return true;}catch{return false;}
 };
 expect(allowed(second)).toBe(true);
 expect(allowed({...second,state:"b"})).toBe(false);
 expect(allowed({...second,context:"other"})).toBe(false);
 expect(allowed({...second,panels:[]})).toBe(false);
});
test("并排面板独立挂载，十次打开设置不重读工作台或内容",async()=>{
 const calls:string[]=[];
 const panels=["tasks","calendar","tasks"].map((moduleKey,index)=>({workspaceId:"w",panelId:String(index),moduleKey,viewKey:index===2?"today":"main"}));
 const surfaces=new Map<string,unknown>();
 const app=await open("./App.tsx",{width:1260,height:820,platform:"windows",host:{handlers:{
  ready:()=>JSON.stringify({desktop:true,spaceName:"Example",safe:true,language:"zh",mode:"light"}),
  "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
  command:(packet:unknown)=>{
   const {operationId:op,input,id}=JSON.parse(String(packet));
   calls.push(input.operationId??op);
   let result:unknown={items:[],totalCount:0,nextCursor:null,unreadCount:0};
   if(op==="platform.workspaces.read")result={context:"ctx",activeWorkspaceId:"w",workspaces:[{id:"w",name:"Example"}],preferences:{revision:1,workspaceSidebarVisible:true,panelHeadersVisible:true},panels};
   if(op==="platform.plugins.list")result={items:["tasks","calendar"].map(key=>({key,installed:true,enabled:true,registered:true,views:panels.filter(p=>p.moduleKey===key).map(p=>({key:p.viewKey,title:{zh:key,en:key},hosts:["desktopCanvas"]}))}))};
   if(op==="platform.ui.sidebars.read")result={widths:{}};
   if(op==="platform.workspaces.layout.read")result={layout:{...initialLayout(0,.32,1),x:Number(input.panelId)/3,y:0}};
   if(op==="platform.views.open"){
    result={...panels[Number(input.panelId)],surfaceId:input.panelId,sessionId:"view"+input.panelId,generation:1,trustedBuiltin:true,readOnly:false,mount:"desktop",contentRevision:1};
    surfaces.set(input.panelId,result);
   }
   if(op==="platform.views.describe")result=surfaces.get(input.surfaceId);
   if(input.operationId==="tasks/preferences")result={state:"s",value:{}};
   if(op.startsWith("platform.events."))result={subscriptionId:"stream",sequence:0,kind:op.endsWith("subscribe")?"snapshot":"idle",value:[]};
   return JSON.stringify({ok:true,id,result});
  }
 }}});
 try{
  const count=(key:string)=>calls.filter(op=>op===key).length;
  await app.waitUntil(()=>count("tasks/query")>=2&&count("calendar/events")>=1);
  const before=count("platform.workspaces.read");
  for(let index=0;index<10;index++){
   await app.press("id:设置");
   await app.waitFor("id:settings-tab-general");
   await app.keyboard.press("escape");
   await app.waitUntil(()=>!app.shows("id:settings-tab-general"));
  }
  expect(count("platform.workspaces.read")).toBe(before);
  expect(count("platform.workspaces.layout.read")).toBe(3);
  expect(count("platform.views.open")).toBe(3);
  expect(count("platform.views.close")).toBe(0);
  expect(count("tasks/preferences")).toBe(1);
  expect(count("tasks/query")).toBe(2);
  expect(count("calendar/events")).toBe(1);
 }finally{app.dispose();}
});

test("主壳真实挂载、右键菜单无暗幕，系统确认取消后返回工作台",async()=>{
 const calls:string[]=[];
 const app=await open("./App.tsx",{width:1280,height:800,colorScheme:"light",platform:"windows",host:{handlers:{
  ready:()=>JSON.stringify({desktop:true,spaceName:"Example",safe:true,language:"zh",mode:"light"}),
  "window.control":(action:unknown)=>{if(action!=="state")calls.push(String(action));return JSON.stringify({focused:true,maximized:false,fullscreen:false});},
  command:(packet:unknown)=>{
   const operation=JSON.parse(String(packet)).operationId;
   calls.push(operation);
   const result=operation==="platform.workspaces.read"?{context:"ctx",activeWorkspaceId:"w",workspaces:[{id:"w",name:"Example"}],preferences:{workspaceSidebarVisible:true,panelHeadersVisible:true},panels:[{workspaceId:"w",panelId:"p",viewKey:"one",moduleKey:"sample"}]}:
    operation.startsWith("platform.ui.sidebars.")?{widths:{}}:operation==="platform.workspaces.layout.read"?{layout:initialLayout(0,1,1)}:{items:[],unreadCount:12};
   return JSON.stringify({ok:true,result});
  },
 }}});
 try{
  await app.waitFor("text:不可用的面板");
  await app.waitFor("text:9+");
  expect(app.viewStyle("id:unread-badge")?.backgroundColor).toBe("#eaf3ffff");
  expect(badgeColors(light)).toEqual({backgroundColor:"#eaf3ff",color:"#155ba6"});
  expect(badgeColors(dark)).toEqual({backgroundColor:"#203753",color:"#95caff"});
  expect(calls).toContain("platform.plugins.list");
  expect(app.shows("id:mode")).toBe(false);
  expect(app.shows("text:Preview")).toBe(false);
  const reads=()=>calls.filter(action=>action==="platform.workspaces.read").length;
  const beforeResize=reads();
  for(const [width,height] of [[746,533],[1070,533],[1070,810],[746,533],[1280,800]]){
   await app.setViewport(width,height);
   const settings=app.layout("id:设置")!;
   expect(settings.hidden||settings.clipped).toBe(false);
   expect(settings.y+settings.height<=height&&settings.y>height-60).toBe(true);
   expect(app.shows("text:不可用的面板")).toBe(true);
  }
  await app.setViewport(820,640);
  await app.drag("role:splitter[workspace-sidebar]",{x:320,y:0});
  expect(app.layout("id:workspace-island")!.width<=820-589).toBe(true);
  const writes=calls.filter(action=>action.endsWith(".write")).length;
  await app.setViewport(760,640);
  await app.waitFor("id:expand-navigation");
  expect(app.shows("id:workspace-island")).toBe(false);
  await app.press("id:expand-navigation");
  await app.waitFor("id:workspace-island");
  const drawer=app.layout("id:workspace-island")!,frame=app.layout("id:workspace-frame")!;
  expect(drawer.y-frame.y).toBe(8);
  expect(frame.height-drawer.height).toBe(16);
  expect(app.shows("id:expand-navigation")).toBe(false);
  expect(app.layout("id:unread-badge")!.y-app.layout("id:workspace-tools")!.y>=9).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("id:expand-navigation");
  await app.setViewport(1280,800);
  await app.waitFor("id:workspace-island");
  expect(calls.filter(action=>action.endsWith(".write")).length).toBe(writes);
  expect(reads()).toBe(beforeResize);
  const layoutReads=()=>calls.filter(action=>action==="platform.workspaces.layout.read").length;
  const beforeSettings=layoutReads();
  await app.press("id:设置");
  await app.waitFor("id:settings-tab-general");
  await app.keyboard.press("escape");
  await app.waitUntil(()=>!app.shows("id:settings-tab-general"));
  expect(layoutReads()).toBe(beforeSettings);
  await app.rightClick("text:不可用的面板");
  await app.waitFor("text:编辑工作台界面");
  expect(app.shows("id:dialog-backdrop")).toBe(false);
  await app.press("text:编辑工作台界面");
  await app.waitFor("id:清空工作台");
  expect(app.shows("id:调整组件层级")).toBe(false);
  await app.press("id:layout-mask");
  expect(app.shows("id:调整组件层级")).toBe(false);
  await app.rightClick("text:不可用的面板");
  await app.waitFor("text:复制组件");
  expect(app.shows("text:组件置顶")||app.shows("text:组件置底")).toBe(false);
  expect(app.shows("text:更多")).toBe(true);
  await app.keyboard.press("escape");
  const requests:string[][]=[];
  app.onDialog(dialog=>{requests.push(dialog.buttons);return "取消";});
  await app.press("id:清空工作台");
  await app.waitUntil(()=>requests.length===1);
  expect(requests).toEqual([["取消","清空工作台"]]);
  await app.waitFor("id:完成编辑");
  expect(app.shows("text:不可用的面板")).toBe(true);
  await app.drag("text:Example >> nth=0",{x:48,y:0});
  await app.press("id:titlebar-minimize");
  await app.press("id:titlebar-toggle-maximize");
  await app.press("id:titlebar-close");
  expect(calls.filter(action=>["drag","minimize","toggle-maximize","close"].includes(action))).toEqual(["drag","minimize","toggle-maximize","close"]);
  await app.press("id:完成编辑");
  expect(requests.length).toBe(1);
 }finally{app.dispose();}
});
test("三个选目录入口直接交给宿主，无效目录留在启动页",async()=>{
 const actions:string[]=[];
 const app=await open("./App.tsx",{width:1280,height:800,platform:"windows",host:{handlers:{
  ready:()=>JSON.stringify({desktop:true,picker:["D:/Recent"],language:"zh",safe:true}),
  "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
  "window.space":(action:unknown)=>{actions.push(String(action));if(action==="D:/Recent")throw Error("incompatible_root");return "";},
 }}});
 try{
  await app.waitFor("id:打开数据空间");
  await app.press("id:简体中文");
  await app.waitFor("text:English");
  await app.keyboard.press("escape");
  await app.press("id:打开数据空间");
  await app.waitFor("id:新建数据空间");
  expect(app.shows("id:取消")).toBe(false);
  expect(app.shows("id:加入已有空间")).toBe(false);
  await app.press("id:新建数据空间");
  await app.press("text:Recent");
  await app.waitFor("text:无法打开此文件夹，请重试或选择其他文件夹。");
  expect(actions).toEqual(["open","create","D:/Recent"]);
 }finally{app.dispose();}
});
test("文字工具独立挂载，不提供编辑模式切换",async()=>{
 const guest=await open("./TextTools.tsx",{host:{handlers:{}}});
 try{
  await guest.waitFor("text:Preview");
  await guest.waitFor("text:denied");
  expect(guest.shows("id:mode")).toBe(false);
  expect(guest.texts()).toContain("Preview");
 }finally{guest.dispose();}
});

test("桌面 Markdown 编辑模式按钮保持 32 点宽且不显示预览文字",async()=>{
 const editor=await open("./MarkdownWitness.tsx",{width:316,height:640,platform:"windows",host:{handlers:{}}});
 try{
  await editor.host.send("document",JSON.stringify({body:"今日笔记"}));
  await editor.waitFor("label:实时预览");
  expect(editor.layout("label:实时预览")?.width).toBe(32);
  expect(editor.shows("text:Preview")).toBe(false);
  expect(editor.texts().includes("实时预览")).toBe(false);
 }finally{editor.dispose();}
});

test("侧栏变宽后八向手柄布局随画布调整，拖移组件只在松手提交",async()=>{
 for(const colorScheme of ["light","dark"] as const){
  const width=colorScheme==="light"?1280:1040,height=800;
  let panel={...initialLayout(0,1,1),x:.23,y:.2,width:.42,height:.42};
  let sidebar=192,layoutRevision=0;
  const changes:{x:number;y:number;width:number;height:number}[]=[];
  const sideChanges:number[]=[];
  const app=await open("./App.tsx",{width,height,colorScheme,platform:"windows",host:{handlers:{
   ready:()=>JSON.stringify({desktop:true,spaceName:"Example",safe:true,language:"zh",mode:colorScheme}),
   "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
   command:(packet:unknown)=>{
    const {operationId,input}=JSON.parse(String(packet));
    let result:unknown={items:[],unreadCount:0};
    if(operationId==="platform.workspaces.read")result={context:"ctx",activeWorkspaceId:"w",workspaces:[{id:"w",name:"Example"}],preferences:{workspaceSidebarVisible:true,panelHeadersVisible:true},panels:[{workspaceId:"w",panelId:"p",viewKey:"one",moduleKey:"sample"}]};
    if(operationId==="platform.ui.sidebars.read")result={state:"sidebar-0",widths:{"workspace-sidebar":sidebar}};
    if(operationId==="platform.ui.sidebars.write"){sidebar=input.width;sideChanges.push(sidebar);result={state:"sidebar-"+sideChanges.length,widths:{"workspace-sidebar":sidebar}};}
    if(operationId==="platform.workspaces.layout.read")result={layoutState:"panel-"+layoutRevision,layout:panel};
    if(operationId==="platform.workspaces.layout.batch"){const [update]=input.updates;panel={...panel,x:update.x,y:update.y,width:update.width,height:update.height};changes.push({...panel});result={p:"panel-"+ ++layoutRevision};}
    return JSON.stringify({ok:true,result});
   }
  }}});
  try{
   await app.waitFor("text:不可用的面板");
   const divider="role:splitter[workspace-sidebar]";
   await app.waitFor(divider);
   await app.drag(divider,{x:64,y:0});
   expect(sideChanges).toEqual([256]);
   await app.rightClick("text:不可用的面板");
   await app.press("text:编辑工作台界面");
   await app.waitFor("id:layout-mask");await app.press("id:layout-mask");
   const mask=app.layout("id:layout-mask")!;
   const handles=resizeDirections.map(direction=>{
    const frame=app.layout("id:resize-"+direction)!;
    expect([frame.width,frame.height]).toEqual([30,30]);
    return {x:frame.x+15-mask.x,y:frame.y+15-mask.y};
   });
   for(const direction of resizeDirections){
    const d=direction.toLowerCase();
    const x=d.includes("left")?0:d.includes("right")?mask.width:mask.width/2;
    const y=d.includes("top")?0:d.includes("bottom")?mask.height:mask.height/2;
    if(!handles.some(center=>Math.abs(center.x-x)<2&&Math.abs(center.y-y)<2))throw Error(colorScheme+" missing "+direction+" handle at "+x+","+y+": "+JSON.stringify(handles));
   }
   const at={x:mask.width/3,y:mask.height/3};
   const before={...panel};
   await app.touch([{id:1,actions:[{type:"down",target:"id:layout-mask",position:at},{type:"move",position:{x:at.x+27,y:at.y+19}}]}]);
   expect(changes.length).toBe(0);
   await app.touch([{id:1,actions:[{type:"up"}]}]);
   await app.waitUntil(()=>changes.length===1);
   const moved=app.layout("id:layout-mask")!;
   expect([panel.width,panel.height]).toEqual([before.width,before.height]);
   expect(Math.abs(moved.x-mask.x-27)<2&&Math.abs(moved.y-mask.y-19)<2).toBe(true);
  }finally{app.dispose();}
 }
});

test("打开面板失败时用本地化标题说明权限或未决状态",async()=>{
 for(const [locale,code,expected] of [
  ["zh","permission_denied","没有打开“每日笔记”的权限。"],
  ["en","plugin_outcome_unknown","Could not confirm that “Daily notes” opened. Check the workspace before trying again."],
  ["en","fixture_internal_detail","Could not open “Daily notes”. Check whether its extension is available."]
 ] as const){
  let attempted=0;
  const app=await open("./App.tsx",{width:1280,height:800,platform:"windows",host:{handlers:{
   ready:()=>JSON.stringify({desktop:true,spaceName:"Example",safe:false,language:locale,mode:"light"}),
   "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
   command:(packet:unknown)=>{
    const {operationId,id}=JSON.parse(String(packet));
    if(operationId==="platform.views.open"){attempted++;return JSON.stringify({id,ok:false,code});}
    const title={zh:"每日笔记",en:"Daily notes"};
    const result=operationId==="platform.workspaces.read"?{context:"ctx",activeWorkspaceId:"w",workspaces:[{id:"w",name:"Example"}],preferences:{workspaceSidebarVisible:true,panelHeadersVisible:true},panels:[{workspaceId:"w",panelId:"p",moduleKey:"notes",viewKey:"main"}]}:
     operationId==="platform.plugins.list"?{items:[{key:"notes",name:title,installed:true,enabled:true,registered:true,trustedBuiltin:true,bundled:true,views:[{key:"main",title,hosts:["desktopCanvas"]}]}]}:
     operationId==="platform.ui.sidebars.read"?{widths:{}}:operationId==="platform.workspaces.layout.read"?{layoutState:"one",layout:initialLayout(0)}:{items:[],unreadCount:0};
    return JSON.stringify({id,ok:true,result});
   }
  }}});
  try{
   await app.waitFor("text:"+expected);
   expect(attempted).toBe(1);
   expect(app.shows("text:Error: "+code)).toBe(false);
  }finally{app.dispose();}
 }
});
