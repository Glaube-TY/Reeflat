import {expect,open,test} from "nsh/test";

test("推理强度只在交互中绘帧，静止、退后台和关闭时停止",async()=>{
 const app=await open("./EffortSliderWitness.tsx",{width:300,height:150,platform:"windows",clock:{},host:{handlers:{ready:true}}});
 try{
  const clock=app.clock!;
  clock.pause();
  async function sample(){
   await app.host.send("sample");
   return app.host.posts().at(-1)!.data as {requests:number;callbacks:number;pending:number;selected:string};
  }
  const start=await sample();
  await clock.runFor(1000);
  const idle=await sample();
  await app.press("label:高");
  await clock.runFor(500);
  const moved=await sample();
  await clock.runFor(1000);
  const settled=await sample();
  await app.press("label:低");
  await app.setLifecycle("background");
  const hidden=await sample();
  await clock.runFor(1000);
  const background=await sample();
  await app.setLifecycle("active");
  await app.press("label:高");
  await app.host.send("close");
  const closed=await sample();
  await clock.runFor(1000);
  const end=await sample();
  expect(idle).toEqual(start);
  expect(moved.selected).toBe("high");
  expect(moved.callbacks>idle.callbacks).toBe(true);
  expect(settled).toEqual(moved);
  expect(background).toEqual(hidden);
  expect(end).toEqual(closed);
  expect([idle.pending,settled.pending,background.pending,end.pending]).toEqual([0,0,0,0]);
 }finally{app.dispose();}
});
