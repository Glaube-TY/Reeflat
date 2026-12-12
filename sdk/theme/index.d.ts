export type LocalizedText = Readonly<{zh:string; en:string}>;
export interface StaticExtensionManifest {
 readonly format:2;
 readonly minAppVersion:string;
 readonly dataSchemaVersion?:null;
 readonly key:string;
 readonly version:string;
 readonly sdk:1;
 readonly name:LocalizedText;
 readonly runtime:'static';
 readonly entry:null;
 readonly maxInstances:null;
 readonly operations:readonly [];
 readonly providedApis:readonly [];
 readonly apiDependencies:readonly [];
 readonly requiredCapabilities:readonly [];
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
/** Writes the current inert .reeftheme or .reeficon envelope. */
export function pack(directory:string, output:string):Promise<void>;
/** Creates a standalone CSS theme or icon pack source directory. */
export function init(directory:string,kind?:'theme'|'icons'):Promise<void>;
