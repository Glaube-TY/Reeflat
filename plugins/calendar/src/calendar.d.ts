import type {Invoke} from '@reeflat/contracts';
import type {MenuState} from '../../../sdk/plugin/menu-react';

export function mountCalendar(root:HTMLElement, options:{invoke:Invoke;menu:(menu:MenuState)=>unknown;mobile:boolean}):{
  update(state:{language:'zh'|'en';readOnly:boolean;available:boolean;active:boolean;contentRevision:number}):void;
  close():void;
};
