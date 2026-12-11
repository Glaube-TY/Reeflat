import type {MenuAction,MenuState} from '../../../sdk/plugin/menu-react';
export function workbenchMenu(menu:MenuState,actions:MenuAction[],moreLabel:string):MenuState{
 const global=actions.map(action=>({...action,run:()=>{menu.onDismiss?.();action.run?.();}}));
 return {...menu,actions:menu.actions.length?[...menu.actions,{key:'$workbench',label:moreLabel,group:'$workbench',children:global}]:global};
}
