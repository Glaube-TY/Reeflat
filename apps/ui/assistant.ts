import {signal} from "nsh";
import {invoke,type Plugin,type Workbench} from "./workbench";
import {sameSurface,type Surface} from "./view-host";
import type {Reference} from "../../plugins/assistant/src/types";

export type AssistantOperation="settings.read"|"settings.write"|"models.list"|"models.save"|"models.delete"|"models.test"|"models.refresh"|"memory.list"|"memory.save"|"memory.delete"|"sessions.list"|"external.issue"|"external.revoke";
export type AssistantNavigation={identity:()=>string;appearance:Pick<import("./SettingsControls").SettingsScope,"appearance">["appearance"];touch:()=>boolean;share:(item:Reference)=>Promise<void>;handoff:()=>{serial:number;item:Reference}|undefined;consume:(serial:number)=>void;openReference:(item:Reference,returnFocus?:()=>void)=>Promise<void>;openSettings:()=>void;openPanel?:()=>Promise<void>};
export function assistantDrawerAvailable(safeMode:boolean|undefined,plugins:readonly Pick<Plugin,"key"|"installed"|"enabled"|"registered"|"available"|"trustedBuiltin">[]){
 return safeMode===false&&plugins.some(row=>row.key==="assistant"&&row.installed&&row.enabled&&row.registered&&row.available!==false&&row.trustedBuiltin);
}
const referenceOperations={notes:"open-source-note",tasks:"open-task",journal:"open-source-entry",capsules:"open-source-capsule"} as const;
export function assistantDestination(item:Reference){
 if(!Object.hasOwn(referenceOperations,item.pluginKey)||!item.entityId||!item.title)throw Error("navigation_unavailable");
 return {moduleKey:item.pluginKey,viewKey:"main",focus:item.pluginKey!=="tasks",detail:{operationKey:referenceOperations[item.pluginKey as keyof typeof referenceOperations],entityId:item.entityId}};
}
export function shareWorkspace(current:Pick<Workbench,"context"|"activeWorkspaceId"|"selectionState">){
 return current.context+"/"+(current.activeWorkspaceId??"")+"/"+current.selectionState;
}
export function shareSurface(expected:Surface,actual:Surface){
 return sameSurface(expected,actual)&&actual.trustedBuiltin&&actual.readOnly===expected.readOnly;
}
const changes=signal(0),configuration=signal(0);
type ConversationOperation="sessions.create"|"sessions.read"|"sessions.reply-version"|"sessions.search"|"sessions.change"|"sessions.fork"|"sessions.delete"|"sessions.approval"|"groups.list"|"groups.create"|"groups.update"|"groups.delete"|"references.search"|"draft.read"|"draft.save"|"draft.attach"|"run.start"|"run.events"|"run.cancel"|"context.read"|"context.compact"|"confirmations.list"|"confirmations.decide"|"confirmations.check";
export const assistant={
 request:<Result>(operation:AssistantOperation|ConversationOperation,input:object={})=>invoke<Result>("platform.agent."+operation,input),
 changed:()=>changes.set(changes()+1),
 configurationChanged:()=>configuration.set(configuration()+1),
 changes,configuration
};
export function activeCredentials<T extends {external?:boolean;expiresAt?:number}>(sessions:T[],now:number){
 return sessions.filter(row=>row.external&&(row.expiresAt??0)>now);
}
