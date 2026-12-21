import {signal} from "nsh";
import {invoke} from "./workbench";

export type AssistantOperation="settings.read"|"settings.write"|"models.list"|"models.save"|"models.delete"|"models.test"|"models.refresh"|"memory.list"|"memory.save"|"memory.delete"|"sessions.list"|"external.issue"|"external.revoke";
const changes=signal(0),configuration=signal(0);
export const assistant={
 request:<Result>(operation:AssistantOperation,input:object={})=>invoke<Result>("platform.agent."+operation,input),
 changed:()=>changes.set(changes()+1),
 configurationChanged:()=>configuration.set(configuration()+1),
 changes,configuration
};
export function activeCredentials<T extends {external?:boolean;expiresAt?:number}>(sessions:T[],now:number){
 return sessions.filter(row=>row.external&&(row.expiresAt??0)>now);
}
