import {mount,signal,Text,View} from "nsh";
import {Editor} from "./markdown/Editor";
import {TextMergeReview} from "./markdown/MergeReview";
import {LayerHost} from "./LayerHost";
import type {EditorMode} from "./editor-options";

function Witness(){
 const mode=signal<EditorMode>("live"),source=signal("# 原题\n\n🌊正文\n\n<img src=\"asset.png\" alt=\"图\" width=\"160\">"),merge=signal(false),saved=signal("");
 return <View class="flex-1">{(["source","live","preview","split"] as const).map(value=><View role="button" testID={"set-"+value} onPress={()=>{merge.set(false);mode.set(value);}}><Text>{value}</Text></View>)}
 <View role="button" testID="merge" onPress={()=>merge.set(true)}><Text>merge</Text></View>
 {merge()?<TextMergeReview base="旧稿" local="本机" remote="远端" locale="zh" onApply={async body=>{saved.set(body);}}/>:
 <Editor label="正文" profile="full" locale="zh" options={{mode:mode()}} source={source()} image={image=><Text>{"image:"+image.src+":"+image.width}</Text>} onChange={next=>source.set(next)}/>}
 <Text>{saved()}</Text><LayerHost/></View>;
}
mount(Witness);
