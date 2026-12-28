import {
  registerOperation, registerSettings, registerEntitySource, readConfiguration, openCollection,
  watchDomain, importChunkHash, startRecordImport, advanceRecordImport, resumeRecordImport,
  clearRecordImport, rejectOperation
} from '@reeflat/plugin';

const items = openCollection('items');
registerSettings();
registerEntitySource('items');

registerOperation('describe', async ({id}) => {
  const row = await items.get(id);
  return {revision:row.revision, title:row.title};
});

registerOperation('summary', async () => {
  const {values} = await readConfiguration();
  const {matched, totals} = await items.aggregate({metrics:[{op:'sum', field:'amount', as:'amount'}]});
  return {label:values.label, matched, totals};
});

registerOperation('calendar', async ({from, until, cursor}) => {
  if (!(Date.parse(from) < Date.parse(until))) rejectOperation('invalid_argument');
  const page = await items.list({limit:8, cursor, filters:[
    {field:'createdAt', op:'gte', value:from},
    {field:'createdAt', op:'lt', value:until}
  ]});
  const {values} = await readConfiguration();
  return {
    items:page.items.map(row=>({id:row.entityId,title:row.title,start:row.createdAt,label:values.label})),
    nextCursor:page.nextCursor
  };
});

let subscription;
let revision;
registerOperation('observe', async ({provider}) => {
  if (provider === undefined) return revision ?? null;
  await subscription?.stop();
  subscription = undefined;
  revision = undefined;
  if (provider) subscription = await watchDomain(provider, notice => {
    revision = notice.kind === 'event' ? notice.value.revision : undefined;
  });
  return revision ?? null;
});

registerOperation('import-start', async ({jobId, chunk, nextHash = ''}) => {
  const hash = await importChunkHash(chunk, nextHash);
  return startRecordImport(jobId, 'items', hash);
});
registerOperation('import-next', ({jobId, offset, chunk, nextHash = ''}) =>
  advanceRecordImport(jobId, offset, chunk, nextHash));
registerOperation('import-resume', ({jobId}) => resumeRecordImport(jobId));
registerOperation('import-clear', ({jobId}) => clearRecordImport(jobId));
