import type {BuiltinIconName} from './icon-names.js';
export type {BuiltinIconName} from './icon-names.js';
export type IconName=BuiltinIconName | (string & {});
export interface IconOptions {readonly size?:number;readonly label?:string;readonly document?:Document;readonly defaultOnly?:boolean}
export interface IconDescription {readonly name:string;readonly label:Readonly<{zh:string;en:string}>;readonly source:string}
export const iconNames:readonly BuiltinIconName[];
export const defaultIconPack:Readonly<{key:string;name:Readonly<{zh:string;en:string}>;version:string;strokeWidth:number;source:Readonly<{project:string;version:string;commit:string;license:string}>;icons:readonly IconDescription[]}>;
export function isIconName(value:unknown):value is IconName;
/** Discover bundled icons and any additional names from the current document's active pack. */
export function listIcons(document?:Document):readonly IconDescription[];
/** Decorative by default. Label the parent button, or supply label for an informative icon. */
export function createIcon(name:IconName,options?:IconOptions):SVGSVGElement;
export function setIcon(element:Element,name:IconName,options?:IconOptions):SVGSVGElement;
/** @internal The desktop bridge supplies same-origin resources scoped to its workspace. */
export function applyIconPack(pack:{readonly id:string;readonly names?:readonly string[];resolve(name:string):string|undefined;read?(name:string):Promise<Response>}|null,document?:Document):void;
