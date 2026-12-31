import {Scroll,Text,View,cleanup,host,mount,signal,type InputRef} from "nsh";
import {Button} from "./ShellControls";
import {installedTheme} from "./theme-resources";
import {Input} from "./FormControls";
import {LayerHost,layers,presentLayer,modalActive} from "./LayerHost";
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
 cleanup(host.on("mode",value=>{if(value==="dark"||value==="light"||value==="system")void theme.writeMode(value).catch(()=>{});}));
 cleanup(host.on("language",value=>{if(value==="zh"||value==="en"||value==="system")void theme.writeLanguage(value).catch(()=>{});}));
 const contents=signal({text:"",revision:0}), focus=signal(""), offset=signal(0);
 cleanup(host.on("sibling",()=>contents.set({...contents(),revision:contents().revision+1})));
 let first:InputRef|undefined,origin:InputRef|undefined;
 function open(){
  presentLayer({key:"foreground",kind:"modal",placement:"center",returnFocus:()=>origin?.focus(),initialFocus:()=>first?.focus(),content:()=>
   <Scroll testID="layer-scroll" style={{width:260,height:220,backgroundColor:appearanceTokens().surface}} onScroll={event=>offset.set(event.offset.y)}>
    <Input autoFocus testID="first" accessibilityLabel="一" style={{width:240,height:32}} ref={node=>first=node} onFocus={()=>{focus.set("first");}}/>
    <Input testID="locked" disabled accessibilityLabel="禁用" style={{width:240,height:32}}/>
    <Input testID="second" accessibilityLabel="二" style={{width:240,height:32}} onFocus={()=>{focus.set("second");}} value={contents().text} onChange={({value})=>contents.set({...contents(),text:value})} onCompositionChange={event=>layers.composition(event.composing)}/>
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
  <View accessibilityState={{disabled:modalActive()}} importantForAccessibility={modalActive()?"no-hide-descendants":"auto"}>
  <Input testID="origin" accessibilityLabel="原焦点" style={{width:240,height:32}} ref={node=>origin=node} onFocus={()=>focus.set("origin")}/>
  <View testID="open" role="button" onPress={open}><Text>打开</Text></View></View>
  <Text>{theme.language()+":"+theme.mode()}</Text><Text>{"focus:"+focus()}</Text><Text>{"scroll:"+offset()}</Text>
  {packages.length>0&&<View>
   <Button label="新建" variant="primary" icon="reeflat-add" press={open}/>
   <Button label="移除" variant="danger" busy press={open}/>
  </View>}
  <LayerHost/>
 </View>;
}
mount(Witness);
