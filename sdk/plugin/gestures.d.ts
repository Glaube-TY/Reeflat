/** Bind on an element with touch-action:pan-y. Editable, horizontally scrolling and declared gesture regions are excluded. */
export interface SwipeEnd {dx?:number;velocityX?:number;cancelled?:boolean}
export function bindHorizontalSwipe(element:HTMLElement,onSwipe:(direction:'left'|'right')=>void,available?:()=>boolean,options?:{onStart?:(direction:'left'|'right')=>boolean|void;onMove?:(dx:number)=>void;onEnd?:(end:SwipeEnd)=>void|Promise<void>}):()=>void;

export function bindBackNavigation(element:HTMLElement,handler:()=>void|Promise<void>,available:()=>boolean):()=>void;
