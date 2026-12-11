import type {SwipeEnd} from './gestures.js';
export interface PageControl {
 setOpen(open:boolean,instant?:boolean):Promise<void>;
 begin():boolean;
 move(dx:number):void;
 end(input:SwipeEnd):Promise<void>;
 close(instant?:boolean):Promise<boolean>;
 destroy():void;
}
export function bindPage(element:HTMLElement,options:{side:'left'|'right';onOpenChange:(open:boolean)=>void;onPresenceChange?:(present:boolean)=>void;beforeClose?:()=>boolean|Promise<boolean>}):PageControl;
