import {AssistantChat} from '../Chat';
import {useAssistantNavigation} from '../../../../sdk/plugin/assistant-react';
export default function AssistantView({locale,visible=true}:{locale:'zh'|'en';visible?:boolean}){
 const bridge=useAssistantNavigation();
 return <AssistantChat locale={locale} active={visible} attachment={bridge?.attachment}/>;
}
