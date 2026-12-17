import type {JsonValue,Environment,DataFileOptions,DataSaveOptions,ConflictResolution,ConflictResolverOptions} from './index.js';
export {isConflictError,isUnknownOutcomeError,recoverWriteFailure} from './index.js';
export type ViewState = import('./index.js').ViewMount & {
  readonly surfaceId:string;readonly sessionId:string;
  readonly moduleKey:string;readonly viewKey:string;readonly visible:boolean;readonly size?:import('./index.js').BentoSize;readonly options?:Readonly<Record<string,string>>;
  readonly generation:number;readonly state:'active'|'closed';
  /** Coalesced invalidation hint. Reread through authorized APIs; never use this as a business CAS revision. */
  readonly contentRevision:number;
  readonly iconTransport?:'bridge';
  readonly readOnly:boolean;readonly language:'en'|'zh';
  readonly theme:Readonly<Record<string,string>>;
  readonly icons?:Readonly<{key:string;installationId:string;revision:number}>|null;
};
/** Host-bound UI lifecycle; a false result preserves the mounted input and blocks retirement. */
export type PanelDetailHandler=(operation:string,input:{id:string})=>Promise<void>;
export interface ViewLifecycle {
 beforeRetire(handler:()=>Promise<boolean>):()=>void;
 onDetail?(handler:PanelDetailHandler):()=>void;
 onCreate?(handler:()=>Promise<void>):()=>void;
}
export function connectView(): {
 readRecordBasis: typeof import('./index.js').readRecordBasis;
 patchRecord: typeof import('./index.js').patchRecord;
 writeAttachmentChunk: typeof import('./index.js').writeAttachmentChunk;
 readAttachmentChunk: typeof import('./index.js').readAttachmentChunk;
 openCollection: typeof import('./index.js').openCollection;
 openConflictResolver(options?:ConflictResolverOptions):Promise<ConflictResolution>;
 listFileConflicts: typeof import('./index.js').listFileConflicts;
 lookupData(path?:string,options?:DataFileOptions):Promise<JsonValue>;
 saveData(data:JsonValue):Promise<JsonValue>;
 saveData(data:Exclude<JsonValue,string>,options:DataSaveOptions):Promise<JsonValue>;
 loadData<T=JsonValue>(path?:string,options?:DataFileOptions):Promise<T|null>;
 saveData(path:string,data:JsonValue,options?:DataSaveOptions):Promise<JsonValue>;
 removeData(path?:string,options?:DataSaveOptions):Promise<JsonValue|null>;
 dataWriteOutcome(requestId:string,options?:{scope?:'shared'|'device'|'external'}):Promise<JsonValue>;
  reconcileScopedData(requestId:string):Promise<JsonValue>;
  pendingScopedData():Promise<JsonValue[]>;
  forgetScopedData(requestId:string):Promise<void>;
  cancelScopedData(requestId:string):Promise<void>;
  listFileGrants():Promise<JsonValue>;
  getEnvironment():Promise<Environment>;
  systemStatus():Promise<{platform:string;architecture:string;workspaceReady:boolean;storage:'sqlite';timeUTC:string}>;
  /** Transient notices are displayed by the owning workbench, separately from dialogs. */
  notifications:{show(message:string,options?:{key?:string;tone?:'info'|'success'|'warning'|'error'|'progress';duration?:number}):Promise<{update(message:string,options?:{tone?:'info'|'success'|'warning'|'error'|'progress';duration?:number}):Promise<unknown>;close():Promise<unknown>}>};
  openLink(uri:string):Promise<JsonValue>;
  describe(): Promise<ViewState>;
  /** Coordinates are View-local CSS pixels. Null means dismissed before selection. Writes are never retried. */
  openContextMenu(options:{keys:readonly string[];input:JsonValue;x:number;y:number}):Promise<{key:string;result:JsonValue}|null>;
  discover(): Promise<JsonValue>;
  invoke(operationId:string,input:JsonValue):Promise<JsonValue>;
  onState(handler:(state:ViewState)=>void):()=>void;
  close():void;
};

/** Replaces the opt-in --rf-* snapshot and restores original inline values for removed variables. No CSS is injected. */
export function applyTheme(theme:ViewState['theme'], element?:{
  readonly style:{
    getPropertyValue(name:string):string;getPropertyPriority(name:string):string;
    setProperty(name:string,value:string,priority?:string):void;removeProperty(name:string):string;
  };
}):void;
