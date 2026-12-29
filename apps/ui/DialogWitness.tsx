import {mount,Text,View} from "nsh";
import {presentViewDialog} from "./Dialog";
import {LayerHost} from "./LayerHost";

function Witness(){
 return <>
  <View testID="edit" role="button" onPress={()=>presentViewDialog({surfaceId:"surface",mount:"desktop",dialogRequestId:"form"},"en",undefined,34)}><Text>Edit</Text></View>
  <LayerHost titlebar={34}/>
 </>;
}
mount(Witness);
