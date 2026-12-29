import {allocate,assetRuntime} from '../../../apps/ui/view-resources';
import {frameOffset,textBytes,textFrames} from '../../../apps/ui/text-frames';
import {OperationError, type Invoke} from '../../../packages/contracts/src/index';
import {createAssetClient} from '../../../sdk/plugin/assets-client';

export type Locale = 'zh' | 'en';
export type Mode = 'only' | 'new' | 'append';
export interface Selection {
  capsuleId: string;
  revision: number;
  preview: string;
  reviewId: string | null;
  archivedAt: string | null;
}
export interface Capsule extends Selection {
  conflicted?: boolean;
  createdAt: string;
  source?: string;
  sourceUrl: string | null;
  sourceTitle: string | null;
  attachmentCount: number;
  noteId: string | null;
}
export type RecentCapture = Pick<Capsule, 'capsuleId' | 'preview' | 'createdAt'>;
export interface Material extends Capsule {
  body: string;
  attachments: {assetId: string; name: string}[];
}
export interface Review {
  reviewId: string;
  status: 'pending' | 'rejected' | 'archived';
  mode: Mode;
  body: string;
  title: string;
  parentId: string | null;
  noteId: string | null;
  items: Selection[];
  failure: string | null;
}
export interface ReviewInput {
  reviewId: string;
  previousReviewId?: string;
  items: {capsuleId: string; revision: number}[];
  mode: Mode;
  title: string;
  body: string;
  parentId?: string;
  fileId?: string;
  revision?: number;
  versionId?: string;
}
export interface NoteTarget {fileId: string; revision: number; versionId: string}
export interface NoteOption {fileId: string; title: string; path: string}
export type CaptureInput = {
  capsuleId: string; materialId: string; requestId: string; body: string; source: string; sourceUrl: string; assetIds: string[];
};
export type CaptureOutcome = {status: 'confirmed' | 'rejected' | 'unknown'};
type Page<T> = {items: T[]; nextCursor: string | null};

class StagingError extends Error {}

export function capsuleClient(invoke: Invoke, allocateId=allocate) {
  const call = <T,>(key: string, input: unknown) => invoke(key, input) as Promise<T>;
  const assets = createAssetClient(call, assetRuntime);
  type Transfer = {receivedBytes:string|number;revision:number;ready:boolean};
  type Section = {body:string;nextOffset?:string|number|null;pageId?:string|null};
  async function stage(owner:string,body:string) {
    const total = textBytes(body);
    if (total<=1024 && textBytes(JSON.stringify(body))<=1024) return {body};
    const ids = {owner,fileId:await allocateId(),requestId:await allocateId()};
    let state = await call<Transfer>('text-frame',{...ids,totalBytes:String(total)});
    for (const frame of textFrames(body,frameOffset(state.receivedBytes))) {
      state = await call<Transfer>('text-frame',{...ids,revision:state.revision,offset:frame.offset,text:frame.text});
      if (frameOffset(state.receivedBytes)!==frame.end) throw Error('Unexpected text offset');
    }
    if (!state.ready) throw Error('Incomplete text');
    const saved = await call<{fileId:string}>('text-frame',{...ids,revision:state.revision});
    if (saved.fileId!==ids.fileId) throw Error('Unexpected text identity');
    return {body:'',bodyId:saved.fileId};
  }
  async function pages(owner:string,kind:'assets'|'items',entries:unknown[]) {
    let next:string|undefined;
    if (entries.length>4) {
      for (let end=entries.length;end>0;end-=4) {
        const items = entries.slice(Math.max(0,end-4),end);
        next = await call<string>('material-page',{owner,kind,items,...(next?{next}:{})});
        if (!next) throw Error('Incomplete page');
      }
    }
    return next?{pageId:next,[kind==='assets'?'assetIds':'items']:[]}:null;
  }
  async function prepare(owner:string,body:string,kind:'assets'|'items',entries:unknown[]) {
    try { return {...await pages(owner,kind,entries),...await stage(owner,body)}; }
    catch (cause) { throw new StagingError('Staging failed',{cause}); }
  }
  async function expand<T extends (Review|Material)&Section>(result:T):Promise<T> {
    const card = 'capsuleId' in result;
    const owner = card?result.capsuleId:result.reviewId;
    const chunks = [result.body];
    let offset = result.nextOffset;
    while (offset!=null) {
      const part = await call<Section>(card?'read':'review',card?{capsuleId:owner,offset}:{reviewId:owner,offset});
      if (!part.body || part.nextOffset!=null && frameOffset(part.nextOffset)<=frameOffset(offset)) throw Error('Invalid text cursor');
      chunks.push(part.body);
      offset = part.nextOffset;
    }
    let pageId = result.pageId;
    const seen = new Set<string>();
    while (pageId) {
      if (seen.has(pageId)) throw Error('Invalid page cursor');
      seen.add(pageId);
      if (card) {
        const page = await call<{items:Material['attachments'];next:string|null}>('material-read',{owner,kind:'assets',pageId});
        result.attachments.push(...page.items);
        pageId = page.next;
      } else {
        const page = await call<{items:Selection[];next:string|null}>('material-read',{owner,kind:'items',pageId});
        result.items.push(...page.items);
        pageId = page.next;
      }
    }
    result.body = chunks.join('');
    return result;
  }
  async function read(capsuleId:string) {
    return expand(await call<Material&Section>('read',{capsuleId}));
  }
  async function review(operation:string, input:{reviewId:string}):Promise<Review|null> {
    type Step = (Review&Section) | {continuation:string} | null;
    let result = await call<Step>(operation,input);
    let previous:string|undefined;
    while (result && 'continuation' in result) {
      if (!result.continuation || previous===result.continuation) throw Error('Invalid review cursor');
      previous = result.continuation;
      result = await call<Step>('review-reconcile',{reviewId:input.reviewId});
    }
    return result && expand(result);
  }
  return {
    async capture(input:CaptureInput) {
      return call<CaptureOutcome>('capture',{...input,...await prepare(input.capsuleId,input.body,'assets',input.assetIds)});
    },
    captureOutcome: ({requestId, capsuleId}: CaptureInput) => call<CaptureOutcome>('capture-outcome', {requestId, capsuleId}),
    async list(archived:boolean,cursor?:string,query='',signal?:AbortSignal) {
      for (;;) {
        signal?.throwIfAborted();
        const page=await call<Page<Capsule>&{loading?:boolean}>('list',{archived,query,...(cursor?{cursor}:{})});
        signal?.throwIfAborted();
        if (!page.loading) return page;
        if (!page.nextCursor || page.nextCursor===cursor) throw Error('index_stalled');
        cursor=page.nextCursor;
      }
    },
    recent: () => call<RecentCapture[]>('recent', {}),
    read,
    async materials(items:Selection[]) {
      const result:Material[] = [];
      for (const item of items) result.push(await read(item.capsuleId));
      return result;
    },
    async archive(input:ReviewInput) {
      return review('archive',{...input,...await prepare(input.reviewId,input.body,'items',input.items)});
    },
    review: (reviewId: string) => review('review', {reviewId}),
    reconcile: (reviewId: string) => review('review-reconcile', {reviewId}),
    noteTarget: (fileId: string) => call<NoteTarget>('note-target', {fileId}),
    openNote: (capsuleId: string) => call('open-note', {capsuleId}),
    openLink: (uri: string) => call('open-link', {uri}),
    importAsset: assets.importAsset,
    readAsset: assets.readAsset,
    exportAsset: assets.exportAsset,
    async noteTargets(query: string, signal: AbortSignal, cursor?: string) {
      let continuation: string | undefined;
      let completed = -1;
      for (;;) {
        signal.throwIfAborted();
        const page = await call<Page<NoteOption> & {loading?: {cursor: string; completed: number}}>('note-targets', {
          query, ...(cursor ? {cursor} : {}), ...(continuation ? {continuation} : {}),
        });
        signal.throwIfAborted();
        if (!page.loading) return page;
        if (page.loading.completed <= completed || !page.loading.cursor) throw Error('Invalid note targets');
        continuation = page.loading.cursor;
        completed = page.loading.completed;
      }
    },
  };
}
export type CapsuleClient = ReturnType<typeof capsuleClient>;

export function isRejected(error: unknown) {
  return error instanceof StagingError || error instanceof OperationError && ['invalid_argument', 'conflict', 'forbidden', 'not_found',
    'body_too_large', 'capability_unavailable', 'protected_input_quota_exceeded'].includes(error.code);
}
