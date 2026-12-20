export { newReeflatId, isReeflatId } from './uuidv7.ts';

export type { FileMetadata, FileWriteOutcome } from '../../../sdk/plugin/index.js';
export type Invoke = (operationId: string, input: unknown) => Promise<unknown>;
export class OperationError extends Error {
  readonly code: string;
  readonly result?: unknown;
  constructor(code: string, result?: unknown) { super(code); this.code = code; this.result = result; }
}
