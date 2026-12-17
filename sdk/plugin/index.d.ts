export type JsonValue = null | boolean | number | string | readonly JsonValue[] | { [key: string]: JsonValue };
export type JsonObject = { [key:string]:JsonValue };
export type OperationSchema =
  | Readonly<Record<string, never>>
  | { readonly enum: readonly (null | boolean | number | string)[] }
  | { readonly type: 'null'; readonly enum?: readonly null[] }
  | { readonly type: 'boolean'; readonly enum?: readonly boolean[] }
  | { readonly type: 'string'; readonly enum?: readonly string[]; readonly minLength?: number; readonly maxLength?: number }
  | { readonly type: 'number' | 'integer'; readonly enum?: readonly number[]; readonly minimum?: number; readonly maximum?: number }
  | { readonly type: 'array'; readonly items: OperationSchema }
  | { readonly oneOf: readonly OperationSchema[] }
  | OperationObjectSchema;
export interface OperationObjectSchema {
  readonly type: 'object';
  readonly properties: Readonly<Record<string, OperationSchema>>;
  readonly required: readonly string[];
  readonly additionalProperties: false;
  readonly oneOf?: readonly {
    readonly properties?: Readonly<Record<string, OperationSchema>>;
    readonly required?: readonly string[];
  }[];
}
export type CollectionAction = 'list' | 'get' | 'create' | 'update' | 'delete' | 'restore';
export interface CollectionDeclaration {
  readonly key: string;
  readonly operationPrefix?: string;
  readonly apiContractKey: string;
  readonly description?: string;
  readonly transports?: PublicApiDeclaration['transports'];
  readonly operations: readonly CollectionAction[];
  readonly safety?: Readonly<Partial<Record<Exclude<CollectionAction, 'list' | 'get'>, 'routine' | 'high-impact'>>>;
  readonly fields: OperationObjectSchema;
  readonly environments?: EnvironmentSupport;
}
export type PublicApiDeclaration = {
  readonly apiContractKey: string; readonly operations: readonly string[];
  /** Export requests do not grant access; the Host authorizes external callers. */
  readonly transports?: readonly ('http' | 'cli' | 'mcp')[];
};
export type ApiDependencyDeclaration = {
  readonly provider: string; readonly apiContractKey: string;
  readonly operationKey: 'read' | 'write'; readonly required: boolean;
};
export interface EnvironmentSupport {readonly backends?:readonly ('windows'|'linux'|'darwin'|'android'|'ios'|'harmony'|'docker')[];readonly frontends?:readonly ('desktop'|'mobile'|'browser-desktop'|'browser-mobile'|'service')[];readonly capabilities?:readonly string[]}
export interface Environment {readonly backend:string;readonly frontend:'desktop'|'mobile'|'browser-desktop'|'browser-mobile'|'service';readonly os:string;readonly architecture:string;readonly capabilities:readonly string[]}
export function getEnvironment():Promise<Environment>;
export type ViewHost = 'desktopCanvas' | 'mobilePage' | 'mobileBento';
export interface PluginManifestMetadata {
  readonly format:1;
  readonly minAppVersion:string;
  readonly dataSchemaVersion?:number;
  readonly requiredFeatures?:readonly ['sparse-records@1'];
  readonly retiredFields?:Readonly<Record<string, readonly string[]>>;
  readonly appIcon?:string;
}
export type BentoSize = 'S' | 'W';
export interface ViewDeclaration {
  readonly key:string; readonly kind:'component'|'web'; readonly title:{en:string;zh:string};
  readonly role:'primary'|'secondary'; readonly hosts:readonly ViewHost[]; readonly iconKey:string;
  readonly preferredWidth:number; readonly preferredHeight:number; readonly maxInstances:number|null;
  readonly bento?:{readonly sizes:readonly BentoSize[];readonly defaultSize:BentoSize;readonly options?:readonly {readonly key:string;readonly maxLength:number;readonly label:{readonly en:string;readonly zh:string}}[]};
  readonly targetViewKey?:string; readonly entitySourceKey?:string;
  readonly environments?:EnvironmentSupport; readonly operations?:readonly string[];
  readonly entry?:string; readonly resources?:readonly string[];
}
export interface SearchSourceDeclaration {
  readonly key:string; readonly readOperation:string; readonly entitySourceKey:string;
  readonly fields:readonly ('title'|'body')[]; readonly environments?:EnvironmentSupport;
}
export type OperationDeclaration = {
  readonly environments?:EnvironmentSupport;
  readonly key: string; readonly domainOperationKey: 'read' | 'write';
  /** Public method semantics and receipt/pagination instructions for API/MCP callers. */
  readonly description?: string;
  readonly agent?: {readonly safety:'routine'|'high-impact'} & ({readonly outcome:string;readonly allocate?:readonly string[];readonly preserveRequestId?:true}|{readonly useResult:true;readonly staging?:true});
  readonly inputSchema: OperationSchema; readonly outputSchema: OperationSchema;
};
export type OperationFailureCode =
  | 'invalid_argument' | 'not_found' | 'conflict' | 'forbidden' | 'capability_unavailable'
  | 'body_too_large' | 'plugin_storage_quota_exceeded' | 'plugin_index_not_ready'
  | 'plugin_ui_unavailable' | 'plugin_outcome_unknown';
/** Reject the current registered operation without terminating its runtime.
 * This is a business result, never a rollback promise or an authorization grant. */
export function rejectOperation(code: OperationFailureCode): never;
/** Registers an operation declared by this package, during synchronous activation. */
export function registerOperation(key: string, handler: (input: JsonValue) => JsonValue | Promise<JsonValue>): void;
/** Registers a declared native View during activation; no Flutter context or native handle is exposed. */
export function registerView(key: string): void;

/** Opens from a live host View; returns immediately without holding a guest invocation.
 * Confirmation/cancellation later invokes the declared resultOperation with
 * {requestId, confirmed, context}, using a new View request and current authorization.
 * Requires ui.dialog; background and other-plugin calls cannot borrow a View. */
/** full: complete editor; compact: basic writing/live preview; input: source input without toolbar. */
export type MarkdownEditorProfile = 'full' | 'compact' | 'input';
/** Shared editor controls. A supplied mode is fixed; toolbar:false removes formatting tools and commands. */
export interface MarkdownEditorOptions {
  readonly mode?: 'source' | 'live' | 'preview' | 'split';
  readonly toolbar?: boolean;
  /** Empty-content hint, up to 512 UTF-16 units; never saved as Markdown. */
  readonly placeholder?: string;
}
export type LocalizedText = {readonly en: string; readonly zh: string};
export type NativeFormField = {readonly key: string; readonly label: LocalizedText} & (
  | {readonly kind:'text';readonly initial:string}
  | {readonly kind:'number';readonly initial:number}
  | {readonly kind:'toggle';readonly initial:boolean}
);
/** Optional native View commands use the registered View and the same declared operations.
 * Inputs are current form values, or only {id} for itemMenu; results are not rendered as the primary result. */
export type NativeViewCommand = {
  readonly key: string; readonly label: LocalizedText;
  readonly operation: string; readonly placement:'menu'|'toolbar'|'itemMenu'|'create';
};
/** Markdown, choices and date/time pickers use protected dialog input, never View configuration. */
export type NativeDialogField = NativeFormField | (
  {readonly key: string; readonly label: LocalizedText} & (
    | {readonly kind: 'markdown'; readonly initial: string; readonly editorProfile?: MarkdownEditorProfile; readonly editorOptions?: MarkdownEditorOptions}
    /** Canonical UTC ISO string; an empty string means no date. */
    | {readonly kind: 'dateTime'; readonly initial: string; readonly reminder?: {readonly enabledBy:string;readonly provider:string;readonly notificationId:string;readonly registered:boolean}}
    | {readonly kind: 'choice'; readonly initial: string;
       readonly choices: readonly {readonly key: string; readonly label: LocalizedText}[]}
  )
);
/** List results use {id,title,subtitle?} rows and an optional opaque nextCursor.
 * itemOperation receives only {id}; it reuses the current View's declared operation. */
export type NativeListPage = {readonly items: readonly NativeListItem[];
  readonly nextCursor?: string | null; readonly location?: string | LocalizedText};
/** Generic native document workspace. The plugin owns its files and metadata.
 * A read-only declared operation pages <=20 rows; the host loads <=512 unique
 * documents and validates parent references/cycles before publishing the tree.
 * Opening a row calls itemOperation({id}); its protected editor prompt is shown
 * inline. No body text enters View configuration or ordinary operation frames. */
export type NativeMarkdownWorkspacePage = {
  readonly items: readonly {readonly id: string; readonly title: string;
    readonly parentId: string | null; readonly tags: readonly string[]; readonly bookmarked: boolean}[];
  readonly nextCursor?: string | null;
  readonly selectedId?: string | null;
  readonly loading?: {readonly cursor: string; readonly completed: number};
};
export type NativeMarkdownWorkspaceView = {
  readonly key: string; readonly kind: 'nativeForm'; readonly layout: 'markdownWorkspace';
  readonly title: LocalizedText; readonly action: LocalizedText; readonly resultLabel: LocalizedText;
  readonly operation: string; readonly itemOperation: string; readonly resultKey: string;
  readonly fields: readonly []; readonly commands?: readonly NativeViewCommand[];
  readonly continueLoading?: boolean; readonly refreshOnAction?: boolean;
  readonly preferredWidth: number; readonly preferredHeight: number; readonly maxInstances: number | null;
};
export type NativeListItem = {readonly id: string; readonly title: string; readonly subtitle?: string | LocalizedText; readonly icon?: ResourceIcon};
export type NativeDialogPrompt = {readonly title: LocalizedText} & (
  {readonly kind: 'alert'|'confirm'; readonly message: LocalizedText} |
  {readonly kind: 'form'; readonly message?: LocalizedText; readonly fields: readonly NativeDialogField[]} |
  {readonly kind: 'markdown'; readonly editorProfile?: MarkdownEditorProfile; readonly editorOptions?: MarkdownEditorOptions; readonly source: {readonly fileId: string; readonly revision: number; readonly offset?: number}} |
  {readonly kind: 'editor'; readonly documentTitle?: string; readonly editorProfile?: MarkdownEditorProfile; readonly editorOptions?: MarkdownEditorOptions; readonly source: {readonly fileId: string; readonly revision: number; readonly offset?: number}});
export function openDialog(prompt: NativeDialogPrompt,
  resultOperation: string, context: JsonValue, completionOperation?: string): Promise<{readonly requestId: string}>;
export function newId(): Promise<string>;
/** Public operations from a declared provider/contract, filtered by actual read/write grants. */
export function discoverApi(provider: string, apiContractKey: string): Promise<JsonValue>;
/** Invokes the discovered operation ID over the same Broker; no caller, scopes or storage selector. */
/** A manifest's calendarSource names a provided read operation with this input and result. */
export type CalendarRange = {from:string;until:string;fromDay:string;untilDay:string;locale:'en'|'zh';summary?:boolean;cursor?:string};
export type CalendarItem = {id:string;title:string;start:string;end?:string;label?:string};
export type CalendarPage = {items:CalendarItem[];nextCursor:string|null};
export function listCalendarSources(after?:string):Promise<{
  items:{key:string;name:{en:string;zh:string}}[];nextCursor:string|null
}>;
export function readCalendarSource(provider:string,input:CalendarRange):Promise<CalendarPage>;

export function invokeApi(provider: string, apiContractKey: string,
  operationId: string, input: JsonValue): Promise<JsonValue>;
export type ApiWatchEvent =
  | {readonly kind: 'changed'; readonly sequence: number; readonly value: JsonValue}
  | {readonly kind: 'closed'; readonly sequence: number; readonly code: string};
/** Re-read an authorized public read operation after provider SDK changes or
 * committed State changes, including Shared Apply.
 * Callbacks have a read ceiling; closed notices have no SDK data capabilities. */
export function watchApi(provider: string, apiContractKey: string, operationId: string,
  input: JsonValue, handler: (event: ApiWatchEvent) => void | Promise<void>): Promise<{
    readonly value: JsonValue; stop(): Promise<void>;
  }>;
export type ConfigurationSnapshot = {
  readonly revision: number;
  readonly requestId: string | null;
  readonly values: Readonly<Record<string, string | number | boolean>>;
}
export function readConfiguration(): Promise<ConfigurationSnapshot>;
export function writeConfiguration(requestId: string, revision: number,
  values: Record<string, string | number | boolean>): Promise<ConfigurationSnapshot>;
/** Confirmed value changes made through this runtime's SDK; disposed with this generation. */
export function onConfigurationChanged(handler: (snapshot: ConfigurationSnapshot) => void | Promise<void>): () => void;
/** Register the declared scalar configuration in the host's native settings slot during activation. */
export function registerSettings(): void;
/** Register a declared periodic background callback; the returned disposer cancels this generation's resource. */
export function registerInterval(key: string, handler: () => void | Promise<void>): () => void;

/** Owned records require data.own.read or data.own.write and Host authorization.
 * Shared records without a bundled storage plan use entityId and plugin-defined JSON fields. */
export type ModuleDataValue = string | number | boolean | null |
  readonly ModuleDataValue[] | {readonly [field: string]: ModuleDataValue};
export type ModuleDataRecord = Readonly<Record<string, ModuleDataValue>> & {
  readonly revision: number; readonly createdAt: string; readonly updatedAt: string; readonly deletedAt: string | null;
};
export type ModuleDataPage<T extends ModuleDataRecord = ModuleDataRecord> = {
  readonly items: readonly T[]; readonly nextCursor: string | null; readonly totalCount: number; readonly conflictCount?: number;
  readonly queryVector: Readonly<Record<string, {readonly epoch: string; readonly revision: number}>>;
};
export function getRecord<T extends ModuleDataRecord = ModuleDataRecord>(typeKey: string, entityId: string,
  options?: {includeDeleted?: boolean}): Promise<T | null>;
/** AND predicates over own fields and platform metadata; comparisons use scalar field values.
 * Maximum 32 predicates / 7168 UTF-8 JSON bytes. Boolean, reference and identity fields allow eq/ne only.
 * contains matches text substrings (ASCII case-insensitive). anyFilters ORs up to 8 AND groups with the common filters.
 * At most 32 predicates total; comparisons run before count, ordering and paging. Changing predicates invalidates the cursor. */
export type ModuleRecordFilter = {
  readonly field: string; readonly op: 'eq' | 'ne' | 'gt' | 'gte' | 'lt' | 'lte' | 'contains';
  readonly value: string | number | boolean | null;
};
export function listRecords<T extends ModuleDataRecord = ModuleDataRecord>(typeKey: string,
  options?: {deleted?: boolean; limit?: number; cursor?: string | null; descending?: boolean; orderBy?: string; filters?: readonly ModuleRecordFilter[]; anyFilters?: readonly (readonly ModuleRecordFilter[])[]}): Promise<ModuleDataPage<T>>;


/** Typed writes retain original request/entity IDs, CAS and input in protected device-local Runtime.
 * Reusing an unresolved request never resends. Known observations are retained until explicitly forgotten. */
/** Declarative own storage; Host validation enforces bounds and owns all SQL. */
export type ModuleStorageFieldDeclaration = { readonly nullable: boolean } & (
  {readonly type: 'text'; readonly minLength: number; readonly maxLength: number} |
  {readonly type: 'integer'; readonly minimum: number; readonly maximum: number} |
  {readonly type: 'boolean' | 'timestamp'} |
  {readonly type: 'reference'; readonly targetType: string}
);
export type ModuleStorageReferenceDeclaration = {
  readonly sourceIntent: string; readonly targetType: string;
  readonly targetKind: string; readonly relationType: string;
};
export type ModuleStorageTypeDeclaration = {
  readonly key: string; readonly reference: ModuleStorageReferenceDeclaration;
} | {
  readonly key: string; readonly idKey: string;
  readonly fields: Readonly<Record<string, ModuleStorageFieldDeclaration>>;
  /** Up to 8 keys of 1-8 declared fields; includes tombstones, null members remain distinct. */
  readonly uniqueKeys?: readonly (readonly string[])[];
  /** Same field limits; uniqueness applies only to records with deletedAt === null. */
  readonly activeUniqueKeys?: readonly (readonly string[])[];
};
export interface SyncDependency {
  readonly name: string;
  readonly type: string;
  readonly operation: 'upsert' | 'delete' | 'restore';
  readonly fields: readonly string[];
  readonly write: boolean;
}
export type ModuleStorageDeclaration = {readonly format: 1; readonly types: readonly ModuleStorageTypeDeclaration[]};
export type ModuleDataValues = Readonly<Record<string, ModuleDataValue>>;
export type ModuleDataWriteAck = Readonly<Record<string, string | number>> & {readonly revision: number};
/** Declared storage can patch fields on restore. Flexible updates can replace the entire value. Delete and check require empty values. */
export type ModuleRecordMutation = {
  readonly operation: 'create' | 'update' | 'delete' | 'restore' | 'check';
  readonly typeKey: string; readonly entityId: string; readonly expectedRevision: number;
  readonly values: ModuleDataValues;
  readonly replace?: boolean;
};
export type ModuleDataWriteOutcome = {
  readonly requestId: string; readonly createdAt: string;
  readonly outcome: 'unknown' | 'confirmed' | 'rejected'; readonly error: string | null;
} & ({
  readonly operation: 'create' | 'update' | 'delete' | 'restore' | 'patch';
  readonly readHeads?: RecordReadHeads;
  readonly typeKey: string; readonly entityId: string; readonly expectedRevision: number;
  readonly replace?: boolean;
  readonly values: ModuleDataValues; readonly result: ModuleDataWriteAck | null;
} | {
  readonly operation: 'commit'; readonly mutations: readonly ModuleRecordMutation[];
  /** Ordered revisions refer to the original mutation IDs; no business values. */
  readonly result: readonly number[] | null;
});
/** Commit up to 32 records for the same plugin. Retry an interrupted flexible batch with the original request and mutations. */
export function commitRecords(request: {
  requestId: string; mutations: readonly ModuleRecordMutation[];
}): Promise<readonly ModuleDataWriteAck[]>;
export function createRecord<Values extends ModuleDataValues = ModuleDataValues>(typeKey: string,
  options: {entityId: string; requestId: string; values: Values}): Promise<ModuleDataWriteAck>;
export interface AttachmentManifest {
 readonly attachmentId: string;
 readonly versionId: string;
 readonly objectId: string;
 readonly bytes: number;
 readonly sha256: string;
 readonly layout: 'whole';
}
export interface AttachmentWrite {
 readonly manifest: AttachmentManifest;
 readonly requestId: string;
 readonly expectedRevision: number;
 readonly predecessor?: string;
 readonly name: string;
 readonly mime: string;
 readonly offset: number;
 readonly contentBase64?: string;
}
export function writeAttachmentChunk(request: AttachmentWrite): Promise<
 {received: number; complete: false} | {received: number; complete: true; receipt: ModuleDataWriteAck}>;
export function readAttachmentChunk(request: {attachmentId: string; versionId: string; offset: number}): Promise<{
 contentBase64: string; totalBytes: number; offset: number; sha256: string;
}>;
export type RecordReadHeads = Readonly<Record<string, string>>;
export function readRecordBasis<T extends ModuleDataRecord = ModuleDataRecord>(typeKey: string, entityId: string): Promise<{readonly record: T; readonly readHeads: RecordReadHeads} | null>;
export function patchRecord(typeKey: string, entityId: string, options: {requestId: string; readHeads: RecordReadHeads; values: ModuleDataValues}): Promise<ModuleDataWriteAck>;
export function updateRecord<Values extends ModuleDataValues = ModuleDataValues>(typeKey: string, entityId: string,
  options: {requestId: string; expectedRevision: number; values: Partial<Values>; replace?: boolean}): Promise<ModuleDataWriteAck>;
export function deleteRecord(typeKey: string, entityId: string,
  options: {requestId: string; expectedRevision: number}): Promise<ModuleDataWriteAck>;
export function restoreRecord(typeKey: string, entityId: string,
  options: {requestId: string; expectedRevision: number}): Promise<ModuleDataWriteAck>;
export function pendingRecordWrites(): Promise<readonly string[]>;
export function recordWriteOutcome(requestId: string): Promise<ModuleDataWriteOutcome | null>;
/** Release a known execution observation after consuming it. Unknown inputs remain protected.
 * Shared record history retains committed receipts. Always give new writes fresh request IDs. */
export function forgetRecordWrite(requestId: string): Promise<void>;

export type CollectionListOptions = Parameters<typeof listRecords>[1];
export interface CollectionWriteOptions {
  readonly requestId?: string;
  readonly expectedRevision?: number;
}
export interface PendingCollectionWrite {
  readonly requestId: string;
  readonly entityId: string;
  readonly typeKey: string;
  readonly operation: 'create' | 'update' | 'delete' | 'restore';
  readonly expectedRevision: number;
}
export interface CollectionHandle<T extends ModuleDataRecord = ModuleDataRecord> {
  list(options?: CollectionListOptions): Promise<ModuleDataPage<T>>;
  get(entityId: string, options?: {includeDeleted?: boolean}): Promise<T | null>;
  remember(record: {entityId: string; revision: number; deletedAt?: string | null}): void;
  create(values: ModuleDataValues, options?: {entityId?: string; requestId?: string}): Promise<ModuleDataWriteAck>;
  update(entityId: string, values: ModuleDataValues, options?: CollectionWriteOptions & {replace?: boolean}): Promise<ModuleDataWriteAck>;
  remove(entityId: string, options?: CollectionWriteOptions): Promise<ModuleDataWriteAck>;
  restore(entityId: string, options?: CollectionWriteOptions): Promise<ModuleDataWriteAck>;
  outcome(requestId: string): Promise<ModuleDataWriteOutcome | null>;
  pending(): Promise<readonly string[]>;
  localPending(): readonly PendingCollectionWrite[];
  forget(requestId: string): Promise<void>;
}
export function openCollection<T extends ModuleDataRecord = ModuleDataRecord>(typeKey: string): CollectionHandle<T>;

export type ConflictResolverOptions = {fileId?:string; path?:string; typeKey?:string; entityId?:string};
export type ConflictResolution = {resolved:true; action:'resolved'} | {resolved:false; action:'reload'|'dismissed'};
export function isConflictError(error: unknown): boolean;
export function isUnknownOutcomeError(error: unknown): boolean;
export function recoverWriteFailure<Outcome, Latest>(error:unknown, handlers:{
  checkOutcome(requestId:string):Promise<Outcome>;
  openConflictResolver?(options:ConflictResolverOptions):Promise<ConflictResolution>;
  reload():Promise<Latest>;
}):Promise<{kind:'unknown'; requestId:string; outcome:Outcome} |
  {kind:'conflict'; action:'resolved'|'reload'; latest:Latest} | {kind:'conflict'; action:'dismissed'}>;


/** Own managed files require declared files.own.read/write and an actual Host grant. */
export type FileMetadata = {
  readonly fileId: string; readonly versionId: string; readonly requestId: string;
  readonly revision: number; readonly fileExtension: string; readonly mime: string | null;
  readonly contentHash: string; readonly size: number; readonly deleted: boolean;
  readonly createdAt?: string;
};
export type FileWriteIdentity = {
  fileId: string; requestId: string; expectedRevision: number;
  fileExtension?: string; path?:string; mime?: string | null;
  /** Opaque own-list state; commit rejects when the original snapshot has changed. */
  expectedState?: string;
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
/** Owned retained originals only. Fingerprint CAS; resolve with one request ID and inspect its outcome on lost delivery. */
export function listFileConflicts(options?:FileConflictPage):Promise<{items:FileConflict[];nextCursor:string|null;totalCount:number}>;
export function listFileConflictVersions(options:FileConflictPage&{fileId:string;fingerprint:string}):Promise<{items:FileConflictVersion[];nextCursor:string|null;totalCount:number}>;
export function readFileConflict(options:{fileId:string;fingerprint:string;transactionId?:string;base?:boolean;offset?:number;encoding?:"base64"|"utf8"}):Promise<FileMetadata&{contentBase64?:string;text?:string;offset:number;nextOffset:number|null}>;
export function resolveFileConflict(options:FileConflictSelection):Promise<FileConflictOutcome>;
export function fileConflictOutcome(options:FileConflictSelection):Promise<FileConflictOutcome>;
/** Publish the confirmed current own version as a readable file inside the Host-managed namespace.
 * Optional path changes only the readable location, preserving the immutable file ID and receipts.
 * checkOnly validates availability without writing; revision 0 checks a new ID.
 * External divergent bytes conflict and remain intact. This never retries a business commit. */
export function materializeFile<const Path extends string = string>(fileId: string, options: {revision: number; path?: Path extends `/${string}` | `${string}\\${string}` | `${string}:${string}` | '..' | `../${string}` | `${string}/../${string}` | `${string}/..` ? never : Path; checkOnly?:boolean}): Promise<{
  readonly status: 'ready' | 'available'; readonly fileId: string; readonly revision: number; readonly versionId: string;
}>;
/** Capture one own readable candidate into protected input, with a known presentation base.
 * Requires actual own read and write. Use a fresh request ID; a repeat conflicts rather than recaptures.
 * Read the retained bytes with readFileWriteChunk; inspect fileWriteState after lost delivery. */
export function captureFileCandidate(request: Pick<FileWriteIdentity, 'fileId' | 'requestId'>): Promise<FileWriteProgress>;
export type FileWriteProgress = {
  readonly status: 'uploading'; readonly requestId: string; readonly fileId: string; readonly path: string;
  readonly expectedRevision: number; readonly contentHash?: string; readonly expectedState?: string;
  readonly totalBytes: number; readonly receivedBytes: number;
  readonly revision: number; readonly ready: boolean;
};
/** Local-only own files <=1 MiB. Begin reserves quota; append retains <=8192 decoded bytes.
 * Keep unsubmitted source until acknowledged. Neither begin nor append commits a file.
 * On a lost reply inspect the same request; never retry an uncertain append blindly. */
export function beginFileWrite(request: FileWriteIdentity & {totalBytes: number}): Promise<FileWriteProgress | FileWriteOutcome>;
/** JSON correlation only; valid solely in the current confirmed editor callback. */
export type DialogTextReference = {readonly inputId: string; readonly revision: number; readonly contentHash: string};
/** Copy the pinned source prefix, apply ordered UTF-8 byte edits, then append confirmed text.
 * Both own read/write grants and a fresh request ID are required. Uses the original bounded capture.
 * Never repeat an uncertain preparation: inspect fileWriteState. Commit uses commitFileWrite. */
export function prepareFileWriteFromDialog(request: FileWriteIdentity & {
  input: DialogTextReference; prefixEdits?: readonly {start: number; end: number; text: string}[];
}): Promise<FileWriteProgress>;
/** Apply ordered UTF-8 byte edits to one pinned own file <=1MiB, preserving all other bytes.
 * Requires actual read/write and a fresh request ID; returns retained input, never a commit.
 * After lost delivery inspect fileWriteState. File extension and MIME stay unchanged. */
export function prepareTextFileEdits(request: {fileId:string;requestId:string;expectedRevision:number;expectedVersionId?:string;expectedState?:string;
  edits:readonly {start:number;end:number;text:string}[]}): Promise<FileWriteProgress>;
export function appendFileWrite(request: {requestId: string; revision: number; offset: number} &
  ({text: string; contentBase64?: never} | {contentBase64: string; text?: never})): Promise<FileWriteProgress>;
export function fileWriteState(requestId: string): Promise<FileWriteProgress | FileWriteOutcome>;
/** Protected received source; both own write and read grants. Null revision means immutable pending intent. */
export function readFileWriteChunk(requestId: string, options?: {offset?: number; revision?: number}): Promise<{
  readonly requestId: string; readonly fileId: string; readonly revision: number | null;
  readonly contentHash: string;
  readonly totalBytes: number; readonly receivedBytes: number;
  readonly offset: number; readonly contentBase64: string; readonly nextOffset: number | null;
}>;
/** Complete input uses the original file CAS/commit once. A prior handoff only queries its outcome. */
export function commitFileWrite(request: {requestId: string; revision: number}): Promise<FileWriteOutcome>;
/** Release staging bytes at the observed upload revision. A handed-off write must use its original receipt. */
export function discardFileUpload(request: Pick<FileWriteProgress,'requestId'|'fileId'|'revision'>): Promise<void>;
/** Single-frame writes: <=8192 decoded bytes. On create, presentationPath selects the first device-local publication without changing the logical path. */
export function writeTextFile(request: FileWriteIdentity & { text: string; presentationPath?: string }): Promise<FileWriteOutcome>;
export function writeBase64File(request: FileWriteIdentity & { contentBase64: string; presentationPath?: string }): Promise<FileWriteOutcome>;
export type FileMutationIdentity = Pick<FileWriteIdentity, 'fileId' | 'requestId' | 'expectedRevision' | 'expectedState'>;
/** Soft deletion retains immutable bytes/history. Restore recovers the current tombstone with the same file ID. */
export function deleteFile(request: FileMutationIdentity): Promise<FileWriteOutcome>;
export function restoreFile(request: FileMutationIdentity): Promise<FileWriteOutcome>;
/** Bounded binary range of an own immutable file (<=1 MiB); each reply verifies the full object.
 * Reuse the first reply's revision on subsequent offsets to keep a single version. */
export function readFileChunk(fileId: string, options?: {offset?: number; revision?: number; deleted?: boolean}): Promise<FileMetadata & {
  readonly offset: number; readonly contentBase64: string; readonly nextOffset: number | null;
}>;
/** Defaults to 2048 UTF-16 units. maxTextBytes opts into a UTF-8 limit up to 8192, also bounded by encoded reply size.
 * Offsets/nextOffset are UTF-8 byte boundaries and all literal BOMs remain exact. */
export function readTextFileChunk(fileId: string, options?: {offset?: number; revision?: number; deleted?: boolean;maxTextBytes?:number}): Promise<FileMetadata & {
  readonly offset: number; readonly text: string; readonly nextOffset: number | null;
}>;
/** Same protected-input read/write grants and upload revision as readFileWriteChunk. */
export function readFileWriteTextChunk(requestId: string, options?: {offset?: number; revision?: number;maxTextBytes?:number}): Promise<
  Omit<Awaited<ReturnType<typeof readFileWriteChunk>>, 'contentBase64'> & {readonly text: string}
>;
export function readTextFile(fileId: string, options?: { revision?: number; deleted?: boolean }): Promise<FileMetadata & { text: string }>;
export function readBase64File(fileId: string, options?: { revision?: number; deleted?: boolean }): Promise<FileMetadata & { contentBase64: string }>;
export type FileDisplay = {title:string;icon:string|null};
type FileDisplaySource = {versionId:string;contentHash:string};
/** includeDisplay requires files.own.search and includes the current source identity even on a cache miss. */
export function recentFiles(options: {
  pathPrefix:string;fileExtension:string;limit:number;offset?:number;sortBy?:'updated'|'created';ascendingWindow?:number;includeDisplay?:boolean;
}):Promise<{fileId:string;path:string;updatedAt:string;createdAt:string;source?:FileDisplaySource&{revision:number;display?:FileDisplay}}[]>;
/** Requires files.own.search. Matches display title and exact tag within the own live path and MIME scope.
 * Populate missing projections for their returned source versions before retrying the same page. State identifies the file collection snapshot. */
export function filteredFileDisplays(options:Parameters<typeof recentFiles>[0]&{
 filter:{title?:string;tag?:string;mime:string;scanAfter?:{at?:never;fileId?:never}|{at:string;fileId:string}};
}):Promise<{items:Awaited<ReturnType<typeof recentFiles>>;missing:Awaited<ReturnType<typeof recentFiles>>;state:string}>;
/** Rebuildable display metadata for up to five current own versions, under files.own.search. */
export function cacheFileDisplays(items:readonly (FileDisplaySource&FileDisplay&{fileId:string;tags?:readonly string[];branch?:{parentId:string;updated:string}})[]):Promise<void>;
export function fileBranch(options:{parentId:string;fileExtension:string;mime:string;limit:number;state?:string;offset?:number}):Promise<{
 items:readonly (FileDisplay&{fileId:string;versionId:string;revision:number;tags:readonly string[];updated:string})[];
 missing:readonly {fileId:string;versionId:string;revision:number;contentHash:string}[];
 state:string;totalCount:number;conflicted:boolean;
}>;
/** Reads a managed file by path. logicalOnly resolves its exact registered path without using presented aliases. */
export function lookupFile(path:string,options?:{logicalOnly?:boolean}):Promise<(FileMetadata&{path:string})|null>;
/** Current own file IDs under files.own.search. Unavailable files are omitted. */
export function fileSummaries(fileIds:readonly string[]):Promise<(FileMetadata&{path:string;display?:FileDisplay})[]>;
/** Up to five own files referenced by <pathPrefix>/<fileId>.json under files.own.search. */
export function fileReferenceSummaries(options:{
  pathPrefix:string;referenceMime:string;fileExtension:string;fileMime:string;
  sortBy:'reference'|'created'|'updated';sortOrder:'asc'|'desc';cursor?:string;
}):Promise<{items:Awaited<ReturnType<typeof fileSummaries>>;nextCursor:string|null}>;
export function listFiles(options?: { limit?: number; cursor?: string; deleted?: boolean; newestDeleted?: boolean; newestUpdated?:boolean; fileExtension?:string; createdFrom?: string; createdUntil?: string; pathPrefix?: string }): Promise<{
  readonly totalCount: number;
  readonly items: readonly FileMetadata[]; readonly nextCursor: string | null;
  /** Authorized common-base files excluded before pagination while their originals remain in conflict. */
  readonly conflictCount?: number;
  /** Opaque optimistic state for the list snapshot, scoped to the own module and original Root epoch. */
  readonly state: string;
}>;
/** Unknown inputs survive restart; an existing request is only inspected, never resent. */
export function pendingFileWrites(): Promise<readonly string[]>;
export function fileWriteOutcome(requestId: string): Promise<FileWriteOutcome>;
/** Reconcile an own-file CAS without resending. Obsolete unadmitted requests get a durable device fence; admitted input remains Unknown and preserved. Requires write authorization. */
export function reconcileFileWrite(request:Pick<FileWriteIdentity,'fileId'|'requestId'|'expectedRevision'>):Promise<FileWriteOutcome|{readonly status:'superseded';readonly requestId:string;readonly fileId:string;readonly expectedRevision:number;readonly currentRevision:number}>;

/** Declared files.own.search plus own read grant; a bounded UTF-8 projection, never content authority. */
export function rebuildFileTextIndex(options?: { cursor?: string }): Promise<{
  readonly indexed: number; readonly excludedBinary: readonly string[];
  readonly complete: boolean; readonly nextCursor: string | null;
}>;
/** Plain phrase search of a complete current index, or literal substring with literal:true. Stale indexes reject explicitly. */
export function searchFiles(options: { query: string; limit?: number; cursor?: string; literal?: boolean }): Promise<{
  readonly items: readonly { readonly fileId: string; readonly versionId: string }[];
  readonly nextCursor: string | null;
}>;

/** Confirmed writes/deletes/restores through this runtime's SDK only; bounded to the originating invocation. */
export function onFileChanged(handler: (file: FileMetadata & { readonly status: 'committed' }) => void | Promise<void>): () => void;

/** Host-bound View context. A caller cannot select another View or borrow its resource grants. */
export type ViewMount =
  | {readonly mount:'desktop';readonly workspaceId:string;readonly panelId:string;readonly cardId?:never}
  | {readonly mount:'mobilePrimary';readonly workspaceId?:never;readonly panelId?:never;readonly cardId?:never}
  | {readonly mount:'mobileBento';readonly workspaceId?:never;readonly panelId?:never;readonly cardId:string};
export function viewContext(): Promise<ViewMount & {readonly viewKey:string}>;
export type ResourcePanel = {readonly workspaceId: string; readonly panelId: string; readonly viewKey: string};
export function getViewState(options?: {panel?: ResourcePanel}): Promise<{value: JsonObject; state: string}>;
export function setViewState(value: JsonObject, state: string, options?: {panel?: ResourcePanel}): Promise<{value: JsonObject; state: string}>;
export type ResourceBinding = {readonly bound: boolean; readonly displayName: string | null; readonly state: string | null; readonly hideWindowsShortcutFiles: boolean; readonly launchableOnly: boolean};
/** Explicit scopes are checked against the current installation’s own live panels. */
export function getResourceBinding(slot: string, options?: {panel?: ResourcePanel}): Promise<ResourceBinding>;
export function setResourceOptions(slot: string, options: {state: string; hideWindowsShortcutFiles: boolean; launchableOnly: boolean; panel?: ResourcePanel}): Promise<ResourceBinding>;
/** Native directory selection grants only this installation, package and View slot. */
export function selectResourceDirectory(slot: string): Promise<{readonly cancelled: boolean}>;
export function clearResourceBinding(slot: string, options?: {panel: ResourcePanel; state: string}): Promise<null>;
export type ResourceDirectoryEntry = {readonly entryKey: string; readonly displayName: string; readonly kind: 'file' | 'directory'; readonly size?: number};
export function listResourceDirectory(slot: string, options?: {
  parentEntryKey?: string; offset?: number; limit?: number; panel?: ResourcePanel;
}): Promise<{readonly items: readonly ResourceDirectoryEntry[]; readonly nextOffset: number | null}>;

/** Small PNG for a granted entry. Native list rows accept the same icon value. */
export type ResourceIconSize = 16 | 24 | 32 | 48 | 64 | 96 | 128 | 192 | 256;
export type ResourceIcon = {readonly pngBase64: string};
export function resourceEntryIcon(slot: string, entryKey: string, pixelSize?: ResourceIconSize, options?: {panel?: ResourcePanel}): Promise<ResourceIcon | null>;
/** Requires system.resources.open; launches the system handler for a granted file.
 * These external actions are never automatically retried. An unknown result must not be replayed. */
export function openResourceEntry(slot: string, entryKey: string): Promise<null>;
export function openResourceEntry(slot: string, entryKey: string, options: {panel: ResourcePanel; state: string; requestId: string}): Promise<{requestId: string; outcome: 'confirmed'}>;
export function resourceOpenOutcome(requestId: string): Promise<{requestId: string; outcome: 'confirmed'|'rejected'|'unknown'; error?: string}>;
export const fileOpenOutcome: typeof resourceOpenOutcome;
export const launchOutcome: typeof resourceOpenOutcome;
/** Requires system.resources.context-menu; OS extensions may change or delete the selected entry. */
export function showResourceContextMenu(slot: string, entryKey: string): Promise<null>;

/** The system application catalog, not a business plugin API. Requires system.applications.read. */
export type SystemApplication = {readonly applicationKey: string; readonly displayName: string};
export function listApplications(options?: {query?: string; offset?: number; limit?: number}): Promise<{
  readonly items: readonly SystemApplication[]; readonly nextOffset: number | null;
}>;
export function applicationIcon(applicationKey: string, pixelSize?: ResourceIconSize): Promise<ResourceIcon | null>;
/** Opens an existing system catalog entry; no command, executable path, arguments or environment.
 * Requires system.applications.open and a current native View. Never automatically retried. */
export function openApplication(applicationKey: string): Promise<null>;
/** Opens an absolute http/https URI with the OS handler, with no embedded credentials.
 * Requires system.links.open and a current native View. Never automatically retried. */
export function openLink(uri: string): Promise<null>;
/** Opens an owned file revision as a read-only snapshot in the default desktop app. Requires system.files.open and a writable native View. Never automatically retry an unknown outcome. */
export function openFile(fileId: string, options: {revision: number; name: string}): Promise<null>;

/** Publication includes actual own identity/status, an optional title projection and a declared native open action. */
export type EntitySourceDeclaration = {
  readonly key: string; readonly name: LocalizedText; readonly intents: readonly string[];
  readonly describeOperation?: string;
  readonly open?: {readonly viewKey: string; readonly operationKey: string};
  readonly binding: {readonly kind: 'files'; readonly extensions: readonly string[]} |
    {readonly kind: 'records'; readonly typeKey: string};
};
export type PublishedEntitySource = EntitySourceDeclaration & {readonly provider: string};
export type EntitySourceResolution = {
  readonly provider: string; readonly sourceKey: string; readonly kind: 'entity';
  readonly address: {readonly dataClass: 'platform' | 'module'; readonly ownerDomainKey: string;
    readonly entityTypeKey: string; readonly entityId: string};
  readonly status: 'available' | 'deleted' | 'missing'; readonly revision?: number;
  readonly sourceName: LocalizedText; readonly title?: string; readonly canOpen: boolean;
};
export function registerEntitySource(key: string): void;
/** Requires entities.read, an explicitly consumed intent, and the original caller's D1 read grant. */
export function listEntitySources(intent: string, options?: {readonly limit?: number; readonly cursor?: string | null}):
  Promise<{readonly items: readonly PublishedEntitySource[]; readonly nextCursor: string | null}>;
export function resolveEntitySource(provider: string, sourceKey: string, entityId: string): Promise<EntitySourceResolution>;

/** Opens the declared provider View in the current workspace. Requires a live interactive View,
 * entities.open, and original read/write authorization; never returns private source bytes. */
export function openEntitySource(provider: string, sourceKey: string, entityId: string): Promise<{readonly panelId:string}|{readonly surfaceId:string;readonly generation:number}>;

/** Requests an explicitly published title through the provider's read-only handler.
 * resolveEntitySource remains a host-only identity/status lookup and cannot reenter a guest. */
export function describeEntitySource(provider: string, sourceKey: string, entityId: string): Promise<EntitySourceResolution>;

export type NotificationSourceDeclaration = {readonly key: string; readonly operation: string};
export type NotificationPlanItem = {
  readonly id: string; readonly occurrenceKey: string; readonly fireAt: string;
  readonly title: LocalizedText; readonly body: LocalizedText;
  readonly target?: {readonly sourceKey: string; readonly entityId: string};
};
export type NotificationPlanPage = {readonly items: readonly NotificationPlanItem[]; readonly nextCursor: string | null};
/** Synchronous registration of a declared read operation, not a new process or timer.
 * Items retain a stable UUID and occurrence key. Updates before dispatch replace the same intent.
 * Once attempted, an occurrence is never blindly replayed, including an unknown OS result. */
export function registerNotificationSource(operationKey: string,
  handler: (input: {readonly cursor?: string}) => NotificationPlanPage | Promise<NotificationPlanPage>): void;
export interface NotificationConflictQuery {fireAt:string;windowMinutes?:number;excludeProvider?:string;excludeNotificationId?:string}
export interface NotificationConflicts {readonly bucketStart:number;readonly bucketEnd:number;readonly coverageUntil:number;readonly count:number;
 readonly items:readonly {jobId:string;provider:string;sourceKey:string;notificationId:string;fireAt:number;title:{en:string;zh:string}}[]}
export function notificationConflicts(input:NotificationConflictQuery):Promise<NotificationConflicts>;
export function notificationStatus(): Promise<{readonly enabled: boolean; readonly supported: boolean;
  readonly nativeSupported?: boolean; readonly mode: 'while-running'; readonly configurationState: 'ready' | 'unreadable'; readonly counts: Readonly<Record<string, number>>}>;


export type PluginEvent =
  | {readonly kind: 'event'; readonly sequence: number; readonly value: JsonValue}
  | {readonly kind: 'closed'; readonly sequence: number; readonly code: string};
/** Ephemeral events use an existing declared public read operation's output schema.
 * Requires api.changes.publish and write authorization; no history, replay or commit receipt. */
export function publishEvent(apiContractKey: string, operationKey: string, value: JsonValue): Promise<void>;
/** Requires the same public read dependency and authorization as invokeApi.
 * Ordered, bounded delivery; overflow closes the subscription instead of silently dropping events.
 * Callbacks have a read ceiling and are revoked with either runtime or authorization. */
export function subscribeEvent(provider: string, apiContractKey: string, operationId: string,
  handler: (event: PluginEvent) => void | Promise<void>): Promise<{stop(): Promise<void>}>;


export type PluginJob = {
  readonly requestId: string; readonly operationKey: string; readonly digest: string;
  readonly runAt: string; readonly input: JsonValue; readonly revision: number;
  readonly state: 'queued'|'running'|'completed'|'failed'|'unknown'|'cancelled';
  readonly result: JsonValue; readonly error: string|null;
};
/** Requires jobs.own and the space owner's actual read/write authority; delegated calls cannot enqueue. The declared operation receives {jobId,input}.
 * UTC runAt, <=4 KiB input/result, <=64 retained intents per installation.
 * Runs while the app and original package are enabled; no OS service or cross-device replay.
 * Same request is idempotent. Interrupted running jobs become unknown and never auto-retry. */
export function enqueueJob(operationKey: string,
  request: {requestId: string; runAt: string; input: JsonValue}): Promise<PluginJob>;
export function jobStatus(requestId: string): Promise<PluginJob|null>;
export function listJobs(): Promise<readonly Pick<PluginJob,'requestId'|'operationKey'|'runAt'|'state'|'revision'>[]>;
/** Only a queued job can be cancelled; this cannot cancel an already executed write. */
export function cancelJob(requestId: string, revision: number): Promise<PluginJob>;
/** Only known terminal results can be forgotten; unknown inputs remain protected. */
export function forgetJob(requestId: string, revision: number): Promise<PluginJob>;

/** Plugin-owned named files. Paths are relative to files/<pluginKey>/; own absolute paths resolve identically. */
export type DataFileOptions = {format?:'json'|'text'|'base64';scope?:'shared'|'device'|'external'};
export type DataSaveOptions = DataFileOptions & {requestId?:string;fileId?:string;expectedRevision?:number;expectedHash?:string|null};
export function lookupData(path?:string,options?:DataFileOptions):Promise<{path:string;scope?:string;fileId?:string;revision?:number;contentHash:string;size:number;deleted:boolean}|null>;
export function loadData<T=JsonValue>(path?:string,options?:DataFileOptions):Promise<T|null>;
/** Retains the revision observed by loadData. Errors carry requestId/fileId; resolve Unknown with fileWriteOutcome. */
export function saveData(path:string,data:JsonValue,options?:DataSaveOptions):Promise<JsonValue>;
export function saveData(data:JsonValue):Promise<JsonValue>;
export function saveData(data:Exclude<JsonValue,string>,options:DataSaveOptions):Promise<JsonValue>;
export function removeData(path?:string,options?:DataSaveOptions):Promise<JsonValue|null>;

export function dataWriteOutcome(requestId:string,options?:{scope?:'shared'|'device'|'external'}):Promise<JsonValue>;
export function reconcileScopedData(requestId:string):Promise<JsonValue>;
export function pendingScopedData():Promise<JsonValue[]>;
/** Discard a known terminal scoped-write receipt; unknown inputs remain protected. */
export function forgetScopedData(requestId:string):Promise<void>;
export function cancelScopedData(requestId:string):Promise<void>;
export function listFileGrants():Promise<readonly {id:string;write:boolean;directory:{path:string;displayName:string}}[]>;

export function systemStatus():Promise<{platform:string;architecture:string;workspaceReady:boolean;storage:'sqlite';timeUTC:string}>;

export type DesktopItem={readonly entryKey:string;readonly displayName:string;readonly kind:'file'|'directory'|'system'};
export function listDesktopItems(options?:{query?:string;offset?:number;limit?:number}):Promise<{items:DesktopItem[];nextOffset:number|null}>;
export function desktopIcon(entryKey:string,pixelSize?:ResourceIconSize):Promise<ResourceIcon|null>;
export function openDesktopItem(entryKey:string):Promise<null>;
export function showDesktopContextMenu(entryKey:string):Promise<null>;
export function selectPrograms():Promise<{items:{targetId:string;displayName:string}[];cancelled:boolean}>;
export function programIcon(targetId:string,pixelSize?:ResourceIconSize):Promise<ResourceIcon|null>;
export function openProgram(targetId:string):Promise<null>;
export function showProgramContextMenu(targetId:string):Promise<null>;
export function websiteIcon(uri:string):Promise<ResourceIcon|null>;


/** Pure bounded bitmap normalization: validates and returns an aspect-preserving 32 px PNG (24 px when required by the frame budget). */
export function normalizeIcon(pngBase64:string):Promise<ResourceIcon>;

export {resourceDisplay,defaultResourceDisplay,type ResourceDisplay} from './resource-display.js';
