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
