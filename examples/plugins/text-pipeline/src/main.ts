import {
  invokeApi, registerOperation, rejectOperation,
  type JsonValue, type OperationFailureCode,
} from '@reeflat/plugin';

const failures: readonly OperationFailureCode[] = [
  'invalid_argument', 'forbidden', 'conflict', 'capability_unavailable',
  'body_too_large', 'plugin_ui_unavailable', 'plugin_outcome_unknown',
];
function expose(key: string, handler: (input: JsonValue) => JsonValue | Promise<JsonValue>) {
  registerOperation(key, async input => {
    try { return await handler(input); }
    catch (error) {
      if (error && typeof error === 'object' && 'code' in error &&
          failures.includes(error.code as OperationFailureCode)) {
        rejectOperation(error.code as OperationFailureCode);
      }
      throw error;
    }
  });
}

for (const operation of ['format', 'configuration', 'configure', 'allocate']) {
  expose(operation, input => invokeApi(
    'example-text-tools', 'text-tools', 'example-text-tools/' + operation, input,
  ));
}
