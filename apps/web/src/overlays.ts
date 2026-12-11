import {useSyncExternalStore} from 'react';
import {observeLayers,layerState} from '../../../sdk/plugin/ui.js';
export {useLayer} from '../../../sdk/plugin/layers-react';
export function useModalLayer(){return useSyncExternalStore(observeLayers,()=>layerState().modal,()=>false);}
export function freezeWindowInput(){
 const elements=[document.body,...document.querySelectorAll<HTMLDialogElement>('dialog[open]')];
 const states=elements.map(element=>element.inert);
 for(const element of elements)element.inert=true;
 return()=>elements.forEach((element,index)=>{element.inert=states[index];});
}
