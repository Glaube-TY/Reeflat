import {View,signal} from "nsh";
import {Button,confirmAction} from "./ShellControls";
import {dialog,Field,Label,SettingSelect,Toggle,type SettingsScope} from "./SettingsControls";
import {allocate,invoke} from "./workbench";

type Scalar=string|number|boolean;
type Values=Record<string,Scalar>;
type Rule={type:string;enum?:Scalar[];minimum?:number;maximum?:number;minLength?:number;maxLength?:number};
type Schema={properties:Record<string,Rule>;required?:string[]};
type Collection={key:string;operationPrefix?:string;operations:string[];fields:Schema};
type Usage={collections:Collection[];indexes:{collection:string;field:string;direction:string}[];search:{collection:string;fields:string[]}[]};
type Item=Values&{entityId:string;revision:number};
type Batch={items:Item[];nextCursor?:string};
type Target={key:string;context:string;installationId:string;installationRevision:number};
const unresolved=new Map<string,{index:number;requestId:string}>();

export function formValues(schema:Schema,draft:Values){
 const values:Values=Object.create(null),errors:string[]=[];
 for(const [key,rule] of Object.entries(schema.properties)){
  const raw=Object.hasOwn(draft,key)?draft[key]:undefined;
  if(raw===undefined||raw===""&&rule.type!=="string"){
   if(schema.required?.includes(key))errors.push(key);
   continue;
  }
  let value=raw;
  if(typeof raw==="string"&&["number","integer"].includes(rule.type)&&/^-?(0|[1-9]\d*)(\.\d+)?([Ee][+-]?\d+)?$/.test(raw))value=Number(raw);
  const valid=typeof value==="number"?
   (rule.type==="number"&&Number.isFinite(value)||rule.type==="integer"&&Number.isSafeInteger(value))&&value>=(rule.minimum??-Infinity)&&value<=(rule.maximum??Infinity):
   typeof value==="string"?rule.type==="string"&&(!schema.required?.includes(key)||!!value.trim())&&[...value].length>=(rule.minLength??0)&&[...value].length<=(rule.maxLength??Infinity):
   rule.type==="boolean"&&typeof value==="boolean";
  if(!valid||rule.enum&&!rule.enum.includes(value))errors.push(key);
  else values[key]=value;
 }
 return {values,errors};
}

export async function openCollections(scope:SettingsScope,title:string,target:Target){
 const describe=()=>invoke<Usage>("platform.extensions.usage",target);
 const {collections,indexes,search}=await describe();
 if(!collections.length)return;
 const text=(zh:string,en:string)=>scope.locale()==="zh"?zh:en;
 const identity=JSON.stringify(target),prior=unresolved.get(identity);
 const selected=signal(prior?.index??0),collection=()=>collections[selected()]!,schema=()=>collection().fields;
 const has=(action:string)=>collection().operations.includes(action);
 const request=<T,>(action:string,input:object)=>invoke<T>(target.key+"/"+(collection().operationPrefix??collection().key)+"-"+action,input);
 const orders=()=>indexes.filter(index=>index.collection===collection().key);
 const order=signal(0),query=signal(""),deleted=signal(false),busy=signal(false),rows=signal<Item[]>([]),next=signal("");
 const totals=signal(""),problem=signal(""),pending=signal(prior?.requestId??""),conflict=signal(false);
 const draft=signal<Values>({}),editing=signal<Item|null|undefined>(undefined),dirty=signal(false),invalid=signal<string[]>([]);
 const blocked=()=>busy()||!!pending();
 const failed=()=>text("操作未完成，请核对扩展状态和输入。","Check the extension and your input.");
 const uncertain=()=>text("结果尚未确认，请核对后再操作。","Check the pending result before continuing.");
 const keyword=signal("");
 async function run(action:()=>Promise<void>){
  if(busy())return;
  busy.set(true);problem.set("");
  try{await action();}catch{problem.set(pending()?uncertain():failed());}finally{busy.set(false);}
 }
 async function read(more=false){
  const sort=orders()[order()-1];
  if(!more){rows.set([]);next.set("");totals.set("");}
  if(!keyword()&&!has("list"))return;
  const page={limit:16,...(more?{cursor:next()}:{})};
  const result=keyword()?await request<Batch>("search",{...page,query:keyword()}):
   await request<Batch>("list",{...page,deleted:deleted(),...(sort?{orderBy:sort.field,descending:sort.direction==="desc"}:{})});
  rows.set(more?[...rows(),...result.items]:result.items);
  next.set(result.nextCursor??"");
 }
 async function aggregate(){
  const sum=Object.keys(schema().properties).find(key=>schema().properties[key]?.type==="integer");
  const metrics=[{op:"count",as:"count"},...(sum?[{op:"sum",as:"total",field:sum}]:[])];
  const result=await request<{totals:Values}>("aggregate",{deleted:deleted(),metrics});
  totals.set(text("记录数 ","Records ")+result.totals.count+(sum?" · "+sum+text(" 合计 "," total ")+(result.totals.total??"—"):""));
 }
 function reset(){
  editing.set(undefined);dirty.set(false);conflict.set(false);draft.set({});invalid.set([]);problem.set("");
 }
 async function edit(row:Item|null){
  const current=row&&has("get")?await request<Item>("get",{entityId:row.entityId,includeDeleted:true}):row;
  if(current?.deletedAt)throw Error("deleted");
  const values:Values=Object.create(null);
  for(const [key,rule] of Object.entries(schema().properties)){
   if(current&&Object.hasOwn(current,key))values[key]=current[key]!;
   else if(rule.type==="boolean"&&!rule.enum&&schema().required?.includes(key))values[key]=false;
  }
  reset();draft.set(values);editing.set(current);
 }
 function rejected(code:string){
  unresolved.delete(identity);
  pending.set("");
  conflict.set(code==="conflict");
  problem.set(conflict()?text("记录已更改。请重新读取后核对。","Record changed. Reload to review."):failed());
 }
 async function finish(){
  unresolved.delete(identity);
  pending.set("");reset();await read();
 }
 async function check(){
  await describe();
  const result=await request<{outcome:string;error?:string;requestId:string}>("outcome",{requestId:pending()});
  if(result.requestId!==pending())throw Error("unknown");
  if(result.outcome==="confirmed")await finish();
  else if(result.outcome==="rejected")rejected(result.error??"");
  else problem.set(uncertain());
 }
 async function write(action:string,row?:Item|null,values?:Values){
  if(pending()||unresolved.has(identity))return;
  await describe();
  const entityId=row?.entityId??await allocate(),requestId=await allocate();
  unresolved.set(identity,{index:selected(),requestId});pending.set(requestId);
  try{
   await request(action,{entityId,requestId,...(row?{expectedRevision:row.revision}:{}),...(values?{values}:{}),...(action==="update"?{replace:true}:{})});
  }catch(error){
   const code=error instanceof Error?error.message:"";
   if(["conflict","invalid_argument","invalid_input","forbidden","not_found","unavailable"].includes(code))rejected(code);
   else problem.set(uncertain());
   return;
  }
  await finish();
 }
 function save(){
  const {values,errors}=formValues(schema(),draft());
  invalid.set(errors);
  if(!errors.length)return run(()=>write(editing()?"update":"create",editing(),values));
 }
 function field([key,rule]:[string,Rule]){
  const value=()=>Object.hasOwn(draft(),key)?draft()[key]:undefined;
  const title=key+(schema().required?.includes(key)?" *":"");
  const change=(value:Scalar|undefined)=>{
   const copy={...draft(),[key]:value};
   if(value===undefined)delete copy[key];
   draft.set(copy as Values);dirty.set(true);invalid.set(invalid().filter(name=>name!==key));
  };
  const options=rule.enum??(rule.type==="boolean"&&!schema().required?.includes(key)?[true,false]:undefined);
  return <View style={{gap:4}}>
   {options?<SettingSelect first title={title} disabled={blocked()} locale={scope.locale()} options={["—",...options.map(String)]} selected={options.findIndex(item=>item===value())+1} change={index=>change(options[index-1])}/>:
    rule.type==="boolean"?<Toggle first title={title} disabled={blocked()} checked={value()===true} change={change}/>:
    <><Label text={title}/><Field label={key} value={String(value()??"")} invalid={invalid().includes(key)} disabled={blocked()} set={change}/></>}
   {invalid().includes(key)&&<Label small danger text={text("请核对字段值","Check this value")}/>}
  </View>;
 }
 const summary=(row:Item)=>keyword()&&typeof row.field==="string"&&typeof row.excerpt==="string"
  ?row.field+" · "+row.excerpt
  :Object.keys(schema().properties).filter(key=>Object.hasOwn(row,key)).map(key=>key+" · "+String(row[key]).slice(0,128)).join("   ")||row.entityId;
 function remove(row:Item){
  const restore=deleted();
  confirmAction(scope.locale(),summary(row),restore?text("确认恢复","Confirm restore"):text("确认删除","Confirm delete"),()=>run(()=>write(restore?"restore":"delete",row)));
 }
 function refresh(){keyword.set(query().trim());return run(()=>read());}
 const editor=()=> <View style={{gap:12}}>
  {Object.entries(schema().properties).map(field)}
  <View class="flex-row" style={{gap:10}}>
   <Button label={dirty()?text("放弃修改","Discard changes"):text("返回","Back")} disabled={blocked()} press={reset}/>
   {conflict()&&editing()&&has("get")&&<Button label={text("重读并放弃修改","Discard and reload")} disabled={blocked()} press={()=>run(()=>edit(editing()!))}/>}
   <Button variant="primary" label={text("保存记录","Save record")} disabled={blocked()||conflict()} press={save}/>
  </View>
 </View>;
 const list=()=> <>
  {collections.length>1&&<SettingSelect first title={text("集合","Collection")} options={collections.map(c=>c.key)} selected={selected()} locale={scope.locale()} disabled={blocked()} change={index=>{selected.set(index);query.set("");deleted.set(false);order.set(0);return refresh();}}/>}
  <View class="flex-row flex-wrap" style={{gap:8}}>
   {has("create")&&!deleted()&&<Button variant="primary" label={text("新建记录","New record")} disabled={blocked()} press={()=>run(()=>edit(null))}/>}
   {has("list")&&has("restore")&&<Button label={deleted()?text("返回列表","Back to list"):text("已删除","Deleted")} disabled={blocked()} press={()=>{deleted.set(!deleted());query.set("");return refresh();}}/>}
   {has("aggregate")&&!keyword()&&<Button label={text("统计","Totals")} disabled={blocked()} press={()=>run(aggregate)}/>}
   {has("list")&&<Button label={text("刷新","Refresh")} disabled={blocked()} press={refresh}/>}
  </View>
  {has("search")&&!deleted()&&search.some(entry=>entry.collection===collection().key)&&<View class="flex-row" style={{gap:8}}>
   <Field stretch search label={text("搜索记录","Find records")} value={query()} disabled={blocked()} set={query.set} submit={refresh}/>
   <Button label={text("查找","Find")} disabled={blocked()} press={refresh}/>
  </View>}
  {!!orders().length&&has("list")&&<SettingSelect first title={text("排序","Order")} disabled={blocked()||!!query().trim()} options={[text("默认顺序","Default order"),...orders().map(sort=>sort.field+(sort.direction==="desc"?" ↓":" ↑"))]} selected={order()} locale={scope.locale()} change={index=>{order.set(index);return refresh();}}/>}
  {!!totals()&&<Label bold text={totals()}/>}
  {!busy()&&!rows().length&&!problem()&&<Label small text={text("暂无记录","No records")}/>}
  {rows().map(row=><View class="flex-row items-center" style={{gap:8}}>
   <View class="flex-1"><Label text={summary(row)}/></View>
   {!deleted()&&has("update")&&<Button variant="text" disabled={blocked()} label={text("编辑","Edit")} press={()=>run(()=>edit(row))}/>}
   {has(deleted()?"restore":"delete")&&<Button variant="text" disabled={blocked()} label={deleted()?text("恢复","Restore"):text("删除","Delete")} press={()=>remove(row)}/>}
  </View>)}
  {!!next()&&<Button label={text("加载更多","Load more")} disabled={blocked()} press={()=>run(()=>read(true))}/>}
 </>;
 dialog(scope,"extension-use",title,680,()=> <>
  {editing()===undefined?list():editor()}
  {!!problem()&&<Label danger text={problem()}/>}
  {!!pending()&&<>
   <Label small text={text("操作号 ","Request ")+pending()}/>
   <Button disabled={busy()} label={text("核对结果","Check result")} press={()=>run(check)}/>
  </>}
 </>,()=>!busy()&&(!dirty()||!!pending()));
 void run(prior?check:()=>read());
}
