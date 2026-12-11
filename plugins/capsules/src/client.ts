import {OperationError, type Invoke, type ViewLifecycle} from '@reeflat/contracts';
import {createAssetClient} from '../../../sdk/plugin/assets-client';

export type Locale = 'zh' | 'en';
export type Mode = 'only' | 'new' | 'append';
export interface ViewProps {
  invoke: Invoke;
  locale: Locale;
  lifecycle: ViewLifecycle;
  available: boolean;
  visible: boolean;
  readOnly: boolean;
  contentRevision: number;
  saveAttachment?: (name: string, bytes: Uint8Array) => Promise<string>;
}
export interface Selection {
  capsuleId: string;
  revision: number;
  preview: string;
  reviewId: string | null;
  archivedAt: string | null;
}
export interface Capsule extends Selection {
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

export function capsuleClient(invoke: Invoke) {
  const call = <T,>(key: string, input: unknown) => invoke(key, input) as Promise<T>;
  const assets = createAssetClient(call);
  return {
    capture: (input: CaptureInput) => call<CaptureOutcome>('capture', input),
    captureOutcome: ({requestId, capsuleId}: CaptureInput) => call<CaptureOutcome>('capture-outcome', {requestId, capsuleId}),
    list: (archived: boolean, cursor?: string) => call<Page<Capsule>>('list', {archived, ...(cursor ? {cursor} : {})}),
    recent: () => call<RecentCapture[]>('recent', {}),
    read: (capsuleId: string) => call<Material>('read', {capsuleId}),
    archive: (input: ReviewInput) => call<Review | null>('archive', input),
    review: (reviewId: string) => call<Review | null>('review', {reviewId}),
    reconcile: (reviewId: string) => call<Review | null>('review-reconcile', {reviewId}),
    noteTarget: (fileId: string) => call<NoteTarget>('note-target', {fileId}),
    openNote: (capsuleId: string) => call('open-note', {capsuleId}),
    openLink: (uri: string) => call('open-link', {uri}),
    importAsset: assets.importAsset,
    readAsset: assets.readAsset,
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
  return error instanceof OperationError && ['invalid_argument', 'conflict', 'forbidden', 'not_found',
    'body_too_large', 'capability_unavailable', 'protected_input_quota_exceeded'].includes(error.code);
}
