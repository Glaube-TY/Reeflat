export {createIcon,setIcon,listIcons,iconNames} from './icons.js';
export function copyText(text:string):Promise<void>;
export type CloseReason='outside'|'escape'|'cancel'|'confirm'|'programmatic'|'leave';
export type LayerPosition='center'|'cursor'|'anchor'|'anchor-side'|'bottom'|'top-left'|'top-right'|'bottom-left'|'bottom-right';
export interface LayerOptions {
 modal?:boolean;topLayer?:boolean;position?:LayerPosition;point?:{x:number;y:number};anchor?:HTMLElement;dismissAnchoredLayers?:boolean;
 closeOnOutside?:boolean;closeOnEscape?:boolean;returnFocus?:HTMLElement|null|false|(()=>HTMLElement|null|false);initialFocus?:HTMLElement|string;
 contains?:(target:EventTarget|null,event:MouseEvent)=>boolean;onDismiss?:(reason:CloseReason)=>void|Promise<void>;
}
export interface LayerHandle {element:HTMLElement;reposition():void;dismiss(reason?:CloseReason):void;dispose():void}
export function registerLayer(element:HTMLElement,options?:LayerOptions):LayerHandle;
export function layerContainer(document?:Document):HTMLElement;
export function canAnchorLayer(anchor:HTMLElement):boolean;
export function isTopLayer(element:HTMLElement|null):boolean;
export function layerState(document?:Document):{count:number;modal:boolean};
export function observeLayers(listener:()=>void,document?:Document):()=>void;
export interface DialogOptions extends Omit<LayerOptions,'modal'|'onDismiss'> {
 label?:string;width?:number|string;height?:number|string;presentation?:'drawer';
 beforeClose?:(reason:CloseReason)=>boolean|void|Promise<boolean|void>;onClose?:(reason:CloseReason)=>void;
}
export function openDialog(content:HTMLElement,options?:DialogOptions):LayerHandle&{close(reason?:CloseReason):void};
export function confirm(options:DialogOptions&{document?:Document;message:string;confirmLabel?:string;cancelLabel?:string;tone?:'danger'}):Promise<boolean>;
export type NotificationTone='info'|'success'|'warning'|'error'|'progress';
export interface NotificationOptions {document?:Document;key?:string;tone?:NotificationTone;/** Zero keeps the message visible. Errors and progress default to zero. */duration?:number}
export interface NotificationHandle {element:HTMLElement;update(message:string,options?:NotificationOptions):void;close():void}
export function notify(message:string,options?:NotificationOptions):NotificationHandle;

export function bindPopover(element:HTMLElement,options?:LayerOptions):()=>void;

export function bindSidebarResize(handle:HTMLElement,options:{name:string;min?:number;max?:number}):()=>void;
