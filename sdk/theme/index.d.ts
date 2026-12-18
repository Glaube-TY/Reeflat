export type LocalizedText = Readonly<{zh:string; en:string}>;
export interface StaticExtensionManifest {
 readonly format:1;
 readonly minAppVersion:string;
 readonly key:string;
 readonly version:string;
 readonly name:LocalizedText;
 readonly description?:LocalizedText;
 readonly url?:string;
 readonly author?:string;
 readonly readme?:Readonly<{default:'README.md';zh?:string;en?:string}>;
 readonly appIcon?:string;
 readonly preview?:string;
 readonly runtime:'static';
 readonly entry:null;
 readonly maxInstances:null;
 readonly operations:readonly [];
 readonly providedApis:readonly [];
 readonly apiDependencies:readonly [];
 readonly dependencies:readonly [];
 readonly defaultViewKey:null;
 readonly views:readonly [];
 readonly configuration:readonly [];
 readonly intervals:readonly [];
 readonly storage:null;
 readonly appearance:Readonly<{entry:string|null;resources:readonly string[];icons:Readonly<Record<string,string>>}>;
}
/** Current semantic/component CSS values; palette inputs stay in the host stylesheet. */
export type ThemeVariables=Readonly<Partial<Record<`--rf-${string}`,string>>>;
export function pack(directory:string, output:string, options?:{market?:boolean}):Promise<void>;
export function init(directory:string):Promise<void>;
