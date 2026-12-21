import {Text,View} from "nsh";
import {appearanceTokens} from "../../../../apps/ui/native-appearance";
import type {ViewProps} from "../../../../apps/ui/PluginView";

export function AssistantView(props:ViewProps){
 return <View class="flex-1 items-center justify-center">
  <Text style={{color:appearanceTokens()["text-secondary"],fontSize:14}}>{props.locale==="zh"?"助理对话暂不可用":"Assistant chat unavailable"}</Text>
 </View>;
}
