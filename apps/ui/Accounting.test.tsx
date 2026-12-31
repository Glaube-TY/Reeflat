import {test,expect,open} from "nsh/test";
import {resolveTokens} from "./appearance";
import {chartColors} from "./CategoryChart";
import {tooltipBox,categoryStatistics,trendStatistics} from "./summary-statistics";
import {validMonth,allowedDate,pickerValue} from "./DateControls";
import {ledgerWrites,summarize,periodTotals,type Invoke} from "../../plugins/accounting/src/client";
import {entryState} from "../../plugins/accounting/src/Forms";
import {currencyScale,moneyLimit,decimal,toMinor,monthRange,type Account,type Entry,type Currency} from "../../plugins/accounting/src/model";

test("会计 pending 推进内容修订时只恢复一次，流水仍可刷新",async()=>{
 const app=await open("./AccountingWitness.tsx",{width:900,height:680,platform:"windows"});
 try{
  await app.waitFor("text:−2.00 CNY");
  expect(app.texts().includes("scans=1")).toBe(true);
  await app.press("text:统计");
  await app.waitFor("text:每日收支");
  await app.press("text:每日收支");
  await app.waitFor("id:trend-CNY");
  await app.press("id:refresh");
  await app.waitFor("text:3.00");
  expect(app.layout("id:trend-CNY")?.height).toBe(160);
  expect(app.texts().includes("scans=1")).toBe(true);
 }finally{app.dispose();}
});
test("日期选择器只接收范围内的完整日期",()=>{
 const limits={min:"2024-02-29",max:"2024-03-01",allowEmpty:true};
 for(const value of [limits.min,limits.max])expect(pickerValue(value,false,limits)).toBe(value);
 for(const value of ["","2024-02-","2024-02-28","2024-03-02","2023-02-29"])expect(pickerValue(value,false,limits)).toBe(null);
 expect(pickerValue("2024-02",true,{})).toBe("2024-02-01");
 expect(pickerValue("9999-12",true,{})).toBe(null);
});
test("MonthInput / DateInput 月份边界、空值和对账上下限",()=>{
 for(const month of ["","0001-10","1900-00","2020-1","1000-01","2024-02","2026-13","9999-11","9999-12"])
  expect(validMonth(month)).toBe(!!monthRange(month));
 const dates={min:"2024-02-29",max:"2024-03-01"};
 expect(allowedDate("",dates)).toBe(false);
 expect(allowedDate("",{allowEmpty:true})).toBe(true);
 for(const day of ["2024-02-28","2023-02-29","2024-03-02"])expect(allowedDate(day,dates)).toBe(false);
 for(const day of Object.values(dates))expect(allowedDate(day,dates)).toBe(true);
});
test("CategoryChart 调色板、右缘翻转、长分类和极限金额",()=>{
 const dark=resolveTokens("dark","light"),light=resolveTokens("light","dark");
 expect(chartColors(dark)).toEqual({axis:dark["text-muted"],grid:dark.border,guide:dark["border-strong"],text:dark.text,background:dark["surface-soft"],outline:dark["popover-border"]});
 expect(chartColors(light).background).toBe(light["popover-bg"]);
 const label="长".repeat(64),[row]=categoryStatistics(new Map([[label,BigInt(moneyLimit)]]),"JPY");
 expect(row.value).toBe(moneyLimit);
 for(const width of [128,366,1076]){
  const box=tooltipBox({width,height:160},{x:width-8,y:146},[label,row.amount],line=>line.length*12);
  expect(box.x>=4&&box.x+box.width<=width-4&&box.y+box.height<=156).toBe(true);
  if(width<768)expect(box.texts[0].endsWith("...")).toBe(true);
  else expect(box.x+box.width).toBe(width-20);
 }
 for(const [month,count] of [["2023-02",28],["2024-02",29],["2024-04",30],["2024-12",31]] as const)
  expect(trendStatistics(month,new Map(),"CNY").length).toBe(count);
});
test("趋势浮层在日期轴前向上翻转，顶部空间不足时夹紧",()=>{
 const box=(y:number)=>tooltipBox({width:360,height:160},{x:341,y},["31","收入 0","支出 0"],line=>line.length*8,132);
 expect(box(48).y).toBe(60);
 expect(box(104).y+box(104).height).toBe(92);
 expect(box(49).y).toBe(4);
 expect(box(131).y+box(131).height<=132).toBe(true);
});
test("十一币种、小数精度、退款分流和超安全整数合计",()=>{
 expect(Object.keys(currencyScale).length).toBe(11);
 for(const code of Object.keys(currencyScale) as Currency[]){
  const whole=code==="JPY"||code==="KRW";
  expect(toMinor("1,01",code)).toBe(whole?null:101);
  expect(toMinor("1.001",code)).toBe(null);
  for(const amount of [moneyLimit,-moneyLimit,1,0])expect(toMinor(decimal(amount,code),code)).toBe(amount);
  expect(toMinor(decimal(moneyLimit+1,code),code)).toBe(null);
 }
 const row={currency:"CNY",category:"餐饮",day:"2026-12-01",kind:"expense",amountMinor:100} as Entry;
 const rows:Entry[]=[row,{...row,kind:"refund",amountMinor:35}];
 const detail=summarize(rows,true).totals.get("CNY")!;
 expect([detail.income,detail.expense]).toEqual([35n,100n]);
 const report=summarize(rows,false);
 expect(report.totals.get("CNY")?.categories.get("餐饮")).toBe(65n);
 expect(report.days.get("CNY")?.get(row.day)?.expense).toBe(65n);
 expect(summarize([...Array(10000).fill({...row,amountMinor:moneyLimit}),{...row,amountMinor:1}],true).totals.get("CNY")?.expense).toBe(10000000000000001n);
});
test("分摊必须 2 到 16 条、唯一且合计精确，转账只列同币种他户",()=>{
 const accounts=["CNY","CNY","JPY"].map((currency,index)=>({accountId:String(index),currency} as Account));
 const draft={day:"2026-12-01",kind:"expense" as const,amount:"2",accountId:"0",targetId:"",category:"餐饮",memo:"",tags:"",parts:[]};
 const parts=(n:number)=>Array.from({length:n},(_,i)=>({category:String(i),amount:"1"}));
 for(const n of [1,2,16,17])expect(entryState({...draft,amount:String(n),parts:parts(n)},accounts).valid).toBe(n===2||n===16);
 expect(entryState({...draft,parts:[...parts(1),...parts(1)]},accounts).valid).toBe(false);
 expect(entryState({...draft,parts:parts(3)},accounts).remaining).toBe(-100);
 for(const kind of ["income","refund","adjustment","expense"] as const)
  expect(entryState({...draft,kind,amount:"-5"},accounts).valid).toBe(kind==="adjustment");
 for(const targetId of ["0","1","2"])expect(entryState({...draft,kind:"transfer",targetId},accounts).valid).toBe(targetId==="1");
});
test("六处分配单飞，分配失败零发送，拒绝后实体 ID 复用，支付日去重",async()=>{
 for(const [operation,field] of [["save-account","accountId"],["save-entry","entryId"],["save-budget","budgetId"],["save-schedule","scheduleId"],["post-schedule","entryId"]]){
  const calls:Record<string,string>[]=[],messages:string[]=[];
  let next=0,failAt=1;
  const invoke=(async(_:string,input:Record<string,string>)=>{calls.push(input);return calls.length===1?{outcome:"rejected",reason:"statement_locked"}:{outcome:"confirmed"};}) as Invoke;
  const writes=ledgerWrites(invoke,()=>false,key=>messages.push(key),()=>{},async()=>{if(++next===failAt)throw Error("allocate");return String(next);});
  const entity={field,id:writes.identity("","s:2026-12-21")};
  const first=writes.submit(operation,{},entity);
  expect(writes.hasFlight()).toBe(true);
  expect(await writes.submit(operation,{},entity)).toBe(false);
  expect(await first).toBe(false);
  expect(writes.hasFlight()).toBe(false);
  failAt=3;
  expect(await writes.submit(operation,{},entity)).toBe(false);
  expect(writes.unconfirmed()).toBe(false);
  expect(calls.length).toBe(0);
  expect(await writes.submit(operation,{},entity)).toBe(false);
  expect(messages.at(-1)).toBe("thisAffectsAReconciledDateYourInputIs");
  expect(writes.unconfirmed()).toBe(false);
  if(operation==="post-schedule")entity.id=writes.identity("","s:2026-12-21");
  expect(await writes.submit(operation,{},entity)).toBe(true);
  expect(calls.map(row=>[row[field],row.requestId])).toEqual([["2","4"],["2","5"]]);
 }
});
test("未确认结果只核对不重发，恢复、冲突刷新和分页防环",async()=>{
 let mode="unknown",changes=0;
 const calls:string[]=[];
 const invoke=(async(key:string)=>{
  calls.push(key);
  if(key==="pending")return ["previous"];
  if(key==="totals")return {items:[],nextCursor:"a"};
  if(mode==="conflict"||mode==="down")throw Error(mode);
  return {outcome:mode};
 }) as Invoke;
 const writes=ledgerWrites(invoke,()=>false,()=>{},()=>changes++,async()=>"id");
 await writes.recover(()=>true);
 expect(writes.locked()).toBe(true);
 expect(await writes.submit("save-entry",{})).toBe(false);
 expect(calls).toEqual(["pending","outcome"]);
 mode="rejected";await writes.check();
 mode="conflict";await writes.submit("save-entry",{});
 expect(changes).toBe(2);
 expect(writes.locked()).toBe(false);
 mode="down";await writes.submit("save-entry",{});
 expect(writes.unconfirmed()).toBe(true);
 mode="confirmed";await writes.check();
 expect(writes.locked()).toBe(false);
 expect(await periodTotals(invoke,{},true).catch(error=>error.message)).toBe("invalid_page");
});

test("按币种与本地日期统计金额，超安全整数与退款精确",async()=>{
 const invoke=(async(key:string,query:{cursor?:string})=>{
  if(key!=="totals")throw Error("unexpected_read");
  if(query.cursor)return {state:"same",items:[{keys:["CNY","refund","2026-03-08"],sum:"99",count:2},{keys:["JPY","income","2026-03-09"],sum:"1",count:1}],nextCursor:null};
  return {state:"same",items:[{keys:["CNY","expense","2026-03-08"],sum:"9999999999999999",count:20003}],nextCursor:"more"};
 }) as Invoke;
 const summary=await periodTotals(invoke,{month:"2026-03"},true);
 expect(summary.totals.get("CNY")?.expense).toBe(9999999999999900n);
 expect(summary.days.get("JPY")?.get("2026-03-09")?.income).toBe(1n);
});
