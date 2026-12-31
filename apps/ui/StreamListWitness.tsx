import {mount,signal,Text,View} from "nsh";
import {Button} from "nsh/base";
import {StreamList} from "./StreamList";

mount(()=>{
 const page=(start:number,count:number)=>Array.from({length:count},(_,index)=>({id:String(start+index),height:32,text:String(start+index)}));
 const rows=signal(page(0,20)),replies=signal(page(0,20));
 let jump!:(index:number)=>void;
 return <View class="flex-1">
  <View class="flex-row" style={{height:32}}>
   <Button testID="jump" onPress={()=>jump(5)}>jump</Button>
   <Button testID="grow" onPress={()=>rows.set(rows().map(row=>row.id==="3"?{...row,height:104}:row))}>grow</Button>
   <Button testID="replace" onPress={()=>rows.set(rows().map(row=>row.id==="5"?{...row,text:"updated"}:row))}>replace</Button>
   <Button testID="prepend" onPress={()=>rows.set([...page(-8,8),...rows()])}>prepend</Button>
   <Button testID="trim" onPress={()=>rows.set(rows().slice(8))}>trim</Button>
   <Button testID="append" onPress={()=>replies.set([...replies(),...page(20,1)])}>append</Button>
  </View>
  <View class="flex-1 flex-row">
   <StreamList rows={rows()} identify={row=>row.id} estimatedItemSize={32} bind={move=>jump=move}
    render={row=><View testID={"row-"+row.id} style={{height:row.height}}><Text>{row.text}</Text></View>}/>
   <StreamList rows={replies()} identify={row=>row.id} estimatedItemSize={32} followThreshold={32}
    render={row=><View testID={"reply-"+row.id} style={{height:row.height}}><Text>{row.text}</Text></View>}/>
  </View>
 </View>;
});
