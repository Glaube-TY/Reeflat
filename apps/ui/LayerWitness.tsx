import {Scroll,Text,View,cleanup,host,mount,signal,type InputRef} from "nsh";
import {Input} from "nsh/base";
import {LayerHost,layers,presentLayer,focusRing} from "./LayerHost";
import {appearanceTokens,attachAppearance,hostAppearanceStore,type AppearanceSeed} from "./native-appearance";

function Witness(){
 const seed=signal<AppearanceSeed>({mode:"system",systemLanguage:"zh",safe:false});
 const theme=attachAppearance({store:hostAppearanceStore(seed),source:()=>"native",safe:()=>false,locales:()=>["zh"],packages:()=>[]});
 cleanup(theme.dispose);
 cleanup(host.on("mode",value=>{if(value==="dark"||value==="light"||value==="system")void theme.writeMode(value).catch(()=>{});}));
 cleanup(host.on("language",value=>{if(value==="zh"||value==="en"||value==="system")void theme.writeLanguage(value).catch(()=>{});}));
 const contents=signal(""), focus=signal(""), offset=signal(0);
 let origin:InputRef|undefined;
 function open(){
  const ring=focusRing();
  presentLayer({key:"foreground",kind:"modal",placement:"center",returnFocus:()=>origin?.focus(),focusables:ring.items,focusedIndex:ring.index,content:()=>
   <Scroll testID="layer-scroll" style={{width:260,height:220,backgroundColor:appearanceTokens().surface}} onScroll={event=>offset.set(event.offset.y)}>
    <Input autoFocus testID="first" accessibilityLabel="一" style={{width:240,height:32}} ref={node=>ring.register("first",node)} onFocus={()=>{focus.set("first");ring.focus("first");}}/>
    <Input testID="second" accessibilityLabel="二" style={{width:240,height:32}} ref={node=>ring.register("second",node)} onFocus={()=>{focus.set("second");ring.focus("second");}} value={contents()} onChange={({value})=>contents.set(value)} onCompositionChange={event=>layers.composition(event.composing)}/>
    {Array.from({length:22}, (_,index)=><Text style={{height:28}}>{String(index+1)}</Text>)}
   </Scroll>});
 }
 return <View class="flex-1" testID="appearance-canvas" style={{backgroundColor:appearanceTokens().canvas}}>
  <Input testID="origin" accessibilityLabel="原焦点" style={{width:240,height:32}} ref={node=>origin=node} onFocus={()=>focus.set("origin")}/>
  <View testID="open" role="button" onPress={open}><Text>打开</Text></View>
  <Text>{theme.language()+":"+theme.mode()}</Text><Text>{"focus:"+focus()}</Text><Text>{"scroll:"+offset()}</Text>
  <LayerHost/>
 </View>;
}
mount(Witness);
