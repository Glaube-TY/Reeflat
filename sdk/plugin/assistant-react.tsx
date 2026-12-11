import {createContext,useContext} from 'react';

export type AssistantReference={pluginKey:string;entityId:string;title:string};
export type AssistantAttachment={serial:number;reference:AssistantReference};
export type AssistantBridge={
 attachment?:AssistantAttachment;
 configurationEpoch:number;
 configurationChanged:()=>void;
 request:<Result>(operation:string,input?:Record<string,unknown>)=>Promise<Result>;
 share:(reference:AssistantReference)=>void;
 openReference:(reference:AssistantReference)=>Promise<void>;
 openSettings:()=>void;
 openPanel:()=>Promise<void>;
 changed:()=>void;
 registerDraftGuard?:(check:()=>Promise<boolean>)=>()=>void;
 saveAttachment?:(name:string,bytes:Uint8Array)=>Promise<boolean>;
};
export const AssistantNavigation=createContext<AssistantBridge|null>(null);
export function useAssistantNavigation(){return useContext(AssistantNavigation);}
