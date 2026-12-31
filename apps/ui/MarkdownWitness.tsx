import {FormOutlet} from "./FormRequests";
import {Clipboard,host,cleanup,mount,signal,Text,View} from "nsh";
import {Editor,type MarkdownHandle} from "./markdown/Editor";
import {TextMergeReview} from "./markdown/MergeReview";
import type {EditorMode} from "./editor-options";

function Witness(){
 const mode=signal<EditorMode>("live"),source=signal("# 原题\n\n🌊正文\n\n<img src=\"asset.png\" alt=\"图\" width=\"160\">"),merge=signal(false),saved=signal("");
 const readOnly=signal(false),documentId=signal(0),embedded=signal(false);
 let editor:MarkdownHandle;
 let bindings=0;
 cleanup(host.on("document",value=>{
  const next=JSON.parse(String(value));
  mode.set(next.mode);embedded.set(!!next.embedded);source.set(next.length?next.body.repeat(Math.ceil(next.length/next.body.length)).slice(0,next.length-5)+"尾部END":next.body);documentId.set(documentId()+1);
 }));
 cleanup(host.on("picture",src=>void Clipboard.writeImage(String(src)).then(()=>saved.set("copied"))));
 cleanup(host.on("readOnly",value=>readOnly.set(value===true)));
 cleanup(host.on("insert",value=>{if(!editor.insert(String(value)))throw Error("insert");}));
 cleanup(host.on("focus",value=>editor.navigate(Number(value))));
 cleanup(host.on("external",value=>source.set(String(value))));
 cleanup(host.on("exact",value=>saved.set(source()===value&&editor.position()[0]===value?"exact":"different")));
 cleanup(host.on("snapshot",()=>saved.set(source().length+"|"+source().slice(-16))));
 cleanup(host.on("selection",()=>saved.set([bindings,...editor.position().slice(1)].join("|"))));
 return <View class="flex-1">{(["source","live","preview","split"] as const).map(value=><View role="button" testID={"set-"+value} onPress={()=>{merge.set(false);mode.set(value);}}><Text>{value}</Text></View>)}
 <View role="button" testID="merge" onPress={()=>merge.set(true)}><Text>merge</Text></View>
 {merge()?<TextMergeReview base="旧稿" local="本机" remote="远端" locale="zh" onApply={async body=>{saved.set(body);}}/>:
 <Editor readOnly={readOnly()} onFiles={(files,pick)=>saved.set(pick?"pick":files.map(file=>file.type+"-"+file.size).join(","))} resetToken={documentId()} embedded={embedded()} bind={actions=>{editor=actions;bindings++;}} label="正文" profile="full" locale="zh" options={{mode:mode(),toolbar:!embedded()}} source={source()} image={image=><Text>{"image:"+image.src+":"+image.width}</Text>} onChange={next=>source.set(next)}/>}
 <Text>{saved()}</Text><FormOutlet/></View>;
}
mount(Witness);
