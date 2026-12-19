export function isConflictError(error) {
  return error?.code === 'conflict';
}

export function isUnknownOutcomeError(error) {
  return error?.outcome === 'unknown' || error?.code === 'unknown' || error?.code === 'plugin_outcome_unknown';
}

export async function recoverWriteFailure(error, handlers) {
  if (isUnknownOutcomeError(error) && typeof error.requestId === 'string') {
    const outcome = await handlers.checkOutcome(error.requestId);
    return {kind:'unknown', requestId:error.requestId, outcome};
  }
  if (isConflictError(error)) {
    const target = error.typeKey && error.entityId ? {typeKey:error.typeKey, entityId:error.entityId} :
      error.fileId ? {fileId:error.fileId} : error.path ? {path:error.path} : {};
    const result = await handlers.openConflictResolver?.(target);
    const action = result?.action ?? 'dismissed';
    if (action === 'resolved' || action === 'reload') return {kind:'conflict', action, latest:await handlers.reload()};
    return {kind:'conflict', action:'dismissed'};
  }
  throw error;
}
