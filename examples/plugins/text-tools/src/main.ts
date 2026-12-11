import {
  newId, openDialog, readConfiguration, registerOperation, registerSettings,
  registerView, rejectOperation, writeConfiguration,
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

async function format(input: JsonValue) {
  const { text } = input as { text: string };
  if (text.length > 512) rejectOperation('invalid_argument');
  const { values } = await readConfiguration();
  return { result: String(values.prefix) + (values.uppercase ? text.toUpperCase() : text) };
}
expose('format', format);
expose('configuration', () => readConfiguration());
expose('allocate', async () => ({ requestId: await newId() }));
expose('configure', async input => {
  const value = input as { requestId: string; revision: number; prefix: string; uppercase: boolean };
  if (value.prefix.length > 512) rejectOperation('invalid_argument');
  return writeConfiguration(value.requestId, value.revision, {
    prefix: value.prefix, uppercase: value.uppercase,
  });
});
expose('preview', async input => {
  const { result } = await format(input);
  return openDialog({
    kind: 'alert', title: { en: 'Preview', zh: '预览' },
    message: { en: result || ' ', zh: result || ' ' },
  }, 'preview-closed', null);
});
expose('preview-closed', () => null);
registerSettings();
registerView('main');
