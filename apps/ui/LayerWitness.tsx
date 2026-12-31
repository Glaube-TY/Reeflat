import {FormOutlet,showForm} from "./FormRequests";
import {Scroll,Text,View,cleanup,host,mount,signal,type ViewRef,type InputRef} from "nsh";
import {Button,Commands} from "./ShellControls";
import {documentPreview} from "./DocumentPreview";
import {Editor} from "./markdown/Editor";
import {installedTheme} from "./theme-resources";
import {Input} from "./FormControls";
import {appearanceTokens,attachAppearance,hostAppearanceStore,type AppearanceSeed} from "./native-appearance";

function fixtureResources(resources:Record<string,{mime:string;base64:string}>){
 const names=Object.keys(resources);
 return async (_:string,input:Record<string,unknown>)=>{
  const path=String(input.path),entry=resources[path];
  if(!entry)return {ok:false,code:"not_found"};
  const start=Number(input.offset),source=atob(entry.base64);
  const base64=btoa(source.slice(start,start+Number(input.length)));
  return {ok:true,result:{mime:entry.mime,base64,totalBytes:source.length,sha256:names.indexOf(path).toString(16).padStart(64,"0")}};
 };
}

function Interactions(){
 const count=signal(0),disabled=signal(false);
 const apply=()=>count.set(count()+1);
 const items=()=>[{label:"Refresh",closeOnSelect:false,press:apply},{label:"Apply",press:apply}];
 const workspace=()=>[{label:"Workbench",press:apply}];
 const source=host.params.previewSource;
 const preview=documentPreview<string>({protect:()=>()=>{}},name=><View testID="preview-content" class="shrink" style={{padding:16,gap:8}}>
  <Text>{"Preview "+name}</Text>
  {typeof source==="string"&&<Editor embedded maxRows={12} options={{mode:"live",toolbar:false}} count={false} label="正文" source={source} onChange={()=>{}}/>}
 </View>);
 let anchor:ViewRef;
 cleanup(host.on("disable",()=>disabled.set(true)));
 return <View class="flex-1" style={{padding:20,gap:10}}>
  <Text>{"Count "+count()}</Text>
  <Button testID="help" variant="icon" icon="reeflat-add" label="Help" press={apply}/>
  <Commands source="button" items={items} workspace={workspace} locale="en" disabled={disabled()}>
   <View role="button" testID="local" focusable><Text>Local</Text></View>
  </Commands>
  <Commands source="panel" items={items} workspace={workspace} locale="en">
   <View role="button" testID="panel" focusable><Text>Panel</Text></View>
  </Commands>
  {typeof source==="string"&&<View class="flex-1"/>}
  {preview.card("Note",<View role="button" testID="note" style={{alignSelf:"flex-start"}} focusable ref={node=>anchor=node} onPress={()=>void preview.inspect("Note",anchor)}><Text>Note</Text></View>)}
  <FormOutlet/>
 </View>;
}

function Witness(){
 const css=host.params.stylesheet;
 const installed=host.params.installed as unknown as {row:Parameters<typeof installedTheme>[0];resources:Parameters<typeof fixtureResources>[0]}|undefined;
 const packages=installed?[installedTheme(installed.row,fixtureResources(installed.resources))]:
  typeof css==="string"?[installedTheme({key:"example",context:"local",installationId:"sample",revision:1,
   registered:true,installed:true,enabled:true,appearance:{entry:"style.css",resources:["style.css"],icons:{}}},
   fixtureResources({"style.css":{mime:"text/css",base64:btoa(css)}}))]:[];
 const seed=signal<AppearanceSeed>({theme:packages[0]?.key,mode:"system",systemLanguage:"zh",safe:false});
 const theme=attachAppearance({store:hostAppearanceStore(seed),source:()=>"native",safe:()=>false,locales:()=>["zh"],packages:()=>packages});
 cleanup(theme.dispose);
 if(host.params.interactions)return <Interactions/>;
 cleanup(host.on("mode",value=>{if(value==="dark"||value==="light"||value==="system")void theme.writeMode(value).catch(()=>{});}));
 cleanup(host.on("language",value=>{if(value==="zh"||value==="en"||value==="system")void theme.writeLanguage(value).catch(()=>{});}));
 const contents=signal({text:"",revision:0}), focus=signal(""), offset=signal(0);
 cleanup(host.on("sibling",()=>contents.set({...contents(),revision:contents().revision+1})));
 let first:InputRef|undefined,origin:InputRef|undefined;
 function open(){
  showForm({key:"foreground",returnFocus:()=>origin?.focus(),initialFocus:()=>first?.focus(),content:()=>
   <Scroll testID="layer-scroll" style={{width:260,height:220,backgroundColor:appearanceTokens().surface}} onScroll={event=>offset.set(event.offset.y)}>
    <Input autoFocus testID="first" accessibilityLabel="一" style={{width:240,height:32}} ref={node=>first=node} onFocus={()=>{focus.set("first");}}/>
    <Input testID="locked" disabled accessibilityLabel="禁用" style={{width:240,height:32}}/>
    <Input testID="second" accessibilityLabel="二" style={{width:240,height:32}} onFocus={()=>{focus.set("second");}} value={contents().text} onChange={({value})=>contents.set({...contents(),text:value})}/>
    {Array.from({length:22}, (_,index)=><Text style={{height:28}}>{String(index+1)}</Text>)}
   </Scroll>});
 }
 if(installed)return <View class="flex-1 items-center justify-center" style={{backgroundColor:appearanceTokens().canvas}}>
  <View style={{width:340,gap:16,padding:24,backgroundColor:appearanceTokens().surface,borderRadius:14,borderCurve:"continuous"}}>
   <Text style={{fontSize:20,fontWeight:600,color:appearanceTokens().text}}>示例主题</Text>
   <Button label="新建工作区" variant="primary" icon="reeflat-add" press={open}/>
  </View>
 </View>;
 return <View class="flex-1" testID="appearance-canvas" style={{backgroundColor:appearanceTokens().canvas}}>
  <View>
  <Input testID="origin" accessibilityLabel="原焦点" style={{width:240,height:32}} ref={node=>origin=node} onFocus={()=>focus.set("origin")}/>
  <View testID="open" role="button" onPress={open}><Text>打开</Text></View></View>
  <Text>{theme.language()+":"+theme.mode()}</Text><Text>{"focus:"+focus()}</Text><Text>{"scroll:"+offset()}</Text>
  {packages.length>0&&<View>
   <Button label="新建" variant="primary" icon="reeflat-add" press={open}/>
   <Button label="移除" variant="danger" busy press={open}/>
  </View>}
  <FormOutlet/>
 </View>;
}
mount(Witness);
