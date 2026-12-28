export type ConfigurationSnapshot = {
  readonly revision: number;
  readonly requestId: string | null;
  readonly values: Readonly<Record<string, string | number | boolean>>;
}
export type FileMetadata = {
  readonly fileId: string; readonly versionId: string; readonly requestId: string;
  readonly revision: number; readonly fileExtension: string; readonly mime: string | null;
  readonly contentHash: string; readonly size: number; readonly deleted: boolean;
  readonly createdAt?: string;
};
export type FileWriteOutcome =
  | ({ readonly status: 'committed'; readonly expectedState?: string; readonly conflicted?: boolean } & FileMetadata)
  | { readonly status: 'superseded'; readonly requestId:string; readonly fileId?:string }
  | { readonly status: 'unknown'; readonly requestId: string; readonly fileId?: string;
      readonly contentBase64?: string; readonly contentSize?: number; readonly expectedRevision?: number;
      readonly expectedState?: string;
      readonly fileExtension?: string; readonly path?:string; readonly mime?: string | null; readonly deleted?: boolean };
export type FileConflictPage = {limit?:number;cursor?:string};
export type FileConflict = {fingerprint:string;fileId:string;name:string;versionCount:number;base:{versionId:string;revision:number}|null};
export type FileConflictVersion = {transactionId:string;versionId:string;deviceId:string;local:boolean;revision:number;size:number;deleted:boolean};
export type FileConflictSelection = {requestId:string;conflictFingerprint:string;fileId:string;transactionId:string};
export type FileConflictOutcome = {status:"committed"|"not-found";requestId:string;selection:Omit<FileConflictSelection,"requestId">|null;published:boolean};
export type FileWriteProgress = {
  readonly status: 'uploading'; readonly requestId: string; readonly fileId: string; readonly path: string;
  readonly expectedRevision: number; readonly contentHash?: string; readonly expectedState?: string;
  readonly totalBytes: number; readonly receivedBytes: number;
  readonly revision: number; readonly ready: boolean;
};
export interface NotificationConflicts {readonly bucketStart:number;readonly bucketEnd:number;readonly coverageUntil:number;readonly count:number;
 readonly items:readonly {jobId:string;provider:string;sourceKey:string;notificationId:string;fireAt:number;title:{en:string;zh:string}}[]}

export type Dataset = Readonly<{provider:string;key:string;version:1}>;
export type DatasetEntry = Readonly<{dataset:Dataset;schema:{idKey:string;fields:Readonly<Record<string,string>>;aggregate:boolean}}>;
export type DatasetPage<T> = {items:readonly T[];nextCursor:string|null};
export type DatasetRow = Readonly<Record<string,unknown>>;
export type DatasetOptions = {filters?:readonly {field:string;op:string;value:unknown}[];limit?:number;cursor?:string};
export type AggregateOptions = DatasetOptions & {
  metrics:readonly {op:'count'|'sum'|'avg'|'min'|'max';as:string;field?:string;unitField?:string}[];
  groupBy?:readonly string[];
  date?:{field:string;start:string;end:string;interval:'day'|'week'|'month';offsetMinutes?:number};
  maxRows?:number;maxGroups?:number;
};
export type AggregateResult = {totals:DatasetRow|null;groups:readonly {key:DatasetRow;metrics:DatasetRow}[];matched:number;groupCount:number;calendar:unknown;nextCursor:string|null};
export function discoverDatasets(options?:{after?:string}):Promise<DatasetPage<DatasetEntry>>;
export function listDataset(dataset:Dataset,options?:DatasetOptions & {orderBy?:string;descending?:boolean}):Promise<DatasetPage<DatasetRow>>;
export function getDataset(dataset:Dataset,entityId:string):Promise<DatasetRow>;
export function aggregateDataset(dataset:Dataset,options:AggregateOptions):Promise<AggregateResult>;

export type EntitySource = Readonly<{provider:string;key:string;name:Readonly<{en:string;zh:string}>;intents?:readonly string[];semanticIntents?:readonly string[]}>;
export type EntitySummary = Readonly<{provider:string;sourceKey:string;status:string;canOpen:boolean;revision?:number;title?:string;subtitle?:string;statusBadge?:string;timestamp?:string;iconKey?:string}>;
export function listEntitySources(intent:string,options?:{cursor?:string;limit?:number}):Promise<DatasetPage<EntitySource>>;
export function describeEntitySource(provider:string,sourceKey:string,entityId:string,options?:{rich?:boolean}):Promise<EntitySummary>;

export type RecordImportStatus = Readonly<{jobId:string;typeKey:string;sourceHash:string;expectedHash:string;offset:number;batches:number;state:'ready'|'paused'|'completed'|'failed'|'cancelled';error:string|null}>;
export function importChunkHash(chunk:string,nextHash:string):Promise<string>;
export function startRecordImport(jobId:string,typeKey:string,sourceHash:string):Promise<RecordImportStatus>;
export function recordImportStatus(jobId:string):Promise<RecordImportStatus>;
export function advanceRecordImport(jobId:string,offset:number,chunk:string,nextHash:string):Promise<RecordImportStatus>;
export function resumeRecordImport(jobId:string):Promise<RecordImportStatus>;
export function cancelRecordImport(jobId:string):Promise<RecordImportStatus>;
export function clearRecordImport(jobId:string):Promise<null>;

export type DomainNotice = {kind:'event';sequence:number;value:{domain:string;revision:number}} | {kind:'closed';sequence:number;code:string};
export function watchDomain(provider:string,handler:(event:DomainNotice)=>void|Promise<void>):Promise<{stop():Promise<void>}>;
