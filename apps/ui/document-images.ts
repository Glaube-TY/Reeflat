import keys from "./emoji-keys.json";
import {icons} from "./icons";
import type {IconAsset} from "./appearance";
const emojiKeys=new Set(keys);
const semantic=(name:string):name is keyof typeof icons=>Object.hasOwn(icons,name);
export const emojiKey=(value:string)=>[...value].filter(unit=>unit!=="\uFE0F").map(unit=>unit.codePointAt(0)!.toString(16)).join("-");
function emojiShard(key:string){let hash=2166136261;for(const unit of key)hash=Math.imul(hash^unit.charCodeAt(0),16777619);return (hash>>>0).toString(16).padStart(8,"0").slice(0,2);}
export function documentImage(value:string|null,semanticAssets:typeof icons=icons):{kind:"empty"}|{kind:"semantic";asset:IconAsset}|{kind:"emoji";path:string}{
 if(value===null)return {kind:"empty"};
 if(typeof value!=="string"||value.length>64)throw Error("invalid_document_icon");
 if(semantic(value))return {kind:"semantic",asset:semanticAssets[value]};
 const key=emojiKey(value);if(!emojiKeys.has(key))throw Error("invalid_document_icon");
 return {kind:"emoji",path:"/_reeflat-emoji/"+emojiShard(key)+"/"+key+".webp"};
}
export function applicationImage(record:{installationId:string;revision:string;icon?:string},resolve:(installation:string,revision:string,path:string)=>IconAsset|undefined){
 if(!record.installationId||!record.revision||record.icon!=="app-icon.webp")return;
 return resolve(record.installationId,record.revision,record.icon);
}
