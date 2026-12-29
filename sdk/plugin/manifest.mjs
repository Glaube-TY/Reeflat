import { lstat, readdir, readFile } from 'node:fs/promises';
import { join } from 'node:path';

import {displayPaths} from './display.mjs';
export const manifestDirectory = 'manifest';
const versionPattern = /^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})(?:-rc\.([1-9][0-9]{0,8}))?$/;

const sections = {
  'views.json': ['views', 'defaultViewKey', 'maxInstances'],
  'api.json': ['operations', 'providedApis', 'apiDependencies'],
  'data.json': ['storage', 'collections', 'syncDependencies', 'retiredFields', 'recordIndexes', 'recordSearch', 'datasets'],
  'settings.json': ['configuration'],
  'services.json': ['intervals'],
  'integrations.json': ['entitySources', 'entitySourceIntents', 'semanticIntents', 'calendarSource', 'notificationSources', 'searchSources'],
};
const defaults = {
  views: [], defaultViewKey: null, maxInstances: null,
  operations: [], providedApis: [], apiDependencies: [], dependencies: [],
  configuration: [], intervals: [], storage: null, collections: [],
};

async function readObject(file) {
  if (!(await lstat(file)).isFile()) throw new Error(`${file} must be a regular JSON file`);
  const source = await readFile(file, 'utf8');
  try {
    const value = JSON.parse(source);
    if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('Expected a JSON object');
    return value;
  } catch (error) {
    throw new Error(`${file}: ${error.message}`);
  }
}

function declarationKeys(items = [], field) {
  if (!Array.isArray(items)) throw new Error(`${field} must be an array`);
  const keys = new Set();
  for (const item of items) {
    if (typeof item?.key !== 'string' || keys.has(item.key)) throw new Error(`${field}: invalid or duplicate key "${item?.key}"`);
    keys.add(item.key);
  }
  return keys;
}

const validKey = key => typeof key === 'string' && key.length <= 128 && /^[a-z][a-z0-9]*([._-][a-z0-9]+)*$/.test(key);

export function checkAppIconResource(manifest, files) {
  if (manifest.appIcon === undefined) return;
  const size = files[manifest.appIcon]?.size;
  if (!Number.isInteger(size) || size < 1 || size > 256 * 1024) throw new Error('plugin.json: missing or invalid appIcon resource');
}

function checkSyncDependencies(manifest) {
  const rules = manifest.syncDependencies;
  if (rules === undefined) return;
  const invalid = () => { throw new Error('manifest/data.json: invalid syncDependencies'); };
  if (manifest.runtime === 'static' || !Array.isArray(rules) || rules.length > 64) invalid();
  if (!rules.length) return;
  const types = manifest.storage?.types;
  if (manifest.storage?.format !== 1 || !Array.isArray(types) || types.length > 16) invalid();
  const entities = new Map();
  for (const entity of types) {
    if (!validKey(entity?.key) || entities.has(entity.key)) invalid();
    entities.set(entity.key, entity);
  }
  const signatures = new Map(), identities = new Set();
  for (const rule of rules) {
    if (!rule || Object.keys(rule).length !== 5) invalid();
    const { name, type, operation, fields, write } = rule;
    if (!validKey(name) || name.length > 64 || !entities.has(type) || manifest.collections.some(item => item.key === type) ||
        !['upsert', 'delete', 'restore'].includes(operation) || typeof write !== 'boolean' ||
        !Array.isArray(fields) || fields.length > 8 || new Set(fields).size !== fields.length) invalid();
    const identity = [name, type, operation].join('/');
    const signature = fields.map(field => {
      if (typeof field !== 'string' || !/^[a-z][a-zA-Z0-9]{0,63}$/.test(field)) invalid();
      const entity = entities.get(type);
      if (field === entity.idKey) return 'reference:' + type;
      const attribute = entity.fields?.[field];
      if (attribute?.type === 'reference' && entities.has(attribute.targetType)) return 'reference:' + attribute.targetType;
      if (!['text', 'integer', 'boolean', 'timestamp'].includes(attribute?.type)) invalid();
      return attribute.type;
    }).join('/');
    if (identities.has(identity) || (signatures.has(name) && signatures.get(name) !== signature)) invalid();
    identities.add(identity);
    signatures.set(name, signature);
  }
}

function validChoices(values, choices) {
  return Array.isArray(values) && values.length > 0 && values.length <= choices.length &&
    new Set(values).size === values.length && values.every(value => choices.includes(value));
}

function validEnvironments(value) {
  if (value === undefined) return true;
  if (!value || typeof value !== 'object' || !Object.keys(value).length) return false;
  return Object.entries(value).every(([key, entries]) => {
    if (key === 'frontends') return validChoices(entries, ['desktop', 'mobile', 'browser-desktop', 'browser-mobile', 'service']);
    if (key === 'backends') return validChoices(entries, ['windows', 'linux', 'darwin', 'android', 'ios', 'harmony', 'docker']);
    return key === 'capabilities' && Array.isArray(entries) && entries.length > 0 && entries.length <= 64 &&
      entries.every(validKey) && new Set(entries).size === entries.length;
  });
}

function checkPlacement(manifest) {
  const {views, defaultViewKey, entitySources = [], searchSources = []} = manifest;
  const primary = key => views.find(view => view.key === key && view.role === 'primary');
  const entityTarget = key => entitySources.find(source => source.key === key)?.open?.viewKey;
  if (views.length > 16 || (views.length ? !primary(defaultViewKey) : defaultViewKey !== null)) {
    throw new Error('views.json: expected up to 16 views and a primary defaultViewKey');
  }
  for (const view of views) {
    const invalid = () => { throw new Error(`views.json: invalid view "${view.key}"`); };
    if (!validKey(view.key) || !['web', 'component'].includes(view.kind) || !validKey(view.iconKey) || view.iconKey.length > 64 ||
        !validEnvironments(view.environments) || Object.keys(view.title ?? {}).length !== 2 ||
        ['preferredWidth', 'preferredHeight'].some(key => key in view &&
          (!Number.isFinite(view[key]) || view[key] < 0.000001 || view[key] > 1)) ||
        ['minWidth', 'minHeight'].some(key => key in view &&
          (!Number.isInteger(view[key]) || view[key] < 1 || view[key] > 16384)) ||
        Object.keys(view).some(key => !['key', 'kind', 'role', 'hosts', 'iconKey', 'title', 'preferredWidth', 'preferredHeight', 'minWidth', 'minHeight', 'maxInstances',
          'menus', 'operations', 'environments', 'bento', 'targetViewKey', 'entitySourceKey', 'entry', 'resources'].includes(key)) ||
        !['en', 'zh'].every(locale => typeof view.title?.[locale] === 'string' && view.title[locale].length > 0 && view.title[locale].length <= 128)) invalid();
    if (view.kind === 'web' ? !Array.isArray(view.resources) || !view.resources.includes(view.entry) : 'entry' in view || 'resources' in view) invalid();
    if (view.role === 'primary') {
      if (!validChoices(view.hosts, ['desktopCanvas', 'mobilePage']) || 'targetViewKey' in view || 'bento' in view || 'entitySourceKey' in view) invalid();
      continue;
    }
    const target = primary(view.targetViewKey);
    if (view.role !== 'secondary' || !validChoices(view.hosts, ['desktopCanvas', 'mobileBento']) ||
        !target || !view.hosts.every(host => target.hosts.includes(host === 'mobileBento' ? 'mobilePage' : host)) ||
        ('entitySourceKey' in view && (!validKey(view.entitySourceKey) || entityTarget(view.entitySourceKey) !== view.targetViewKey))) invalid();
    if (view.hosts.includes('mobileBento')) {
      const bento = view.bento;
      if (!validChoices(bento?.sizes, ['S', 'W']) || !bento.sizes.includes(bento.defaultSize) || Object.keys(bento).some(key => !['sizes', 'defaultSize', 'options'].includes(key))) invalid();
      if ('options' in bento) {
        if (!Array.isArray(bento.options) || !bento.options.length || bento.options.length > 8) invalid();
        const fields = new Set();
        for (const field of bento.options) {
          if (!validKey(field?.key) || fields.has(field.key) || Object.keys(field).length !== 3 ||
              !Number.isInteger(field.maxLength) || field.maxLength < 1 || field.maxLength > 1024 ||
              !field.label || Object.keys(field.label).length !== 2 ||
              !['zh', 'en'].every(locale => typeof field.label[locale] === 'string' && field.label[locale].length && field.label[locale].length <= 128)) invalid();
          fields.add(field.key);
        }
      }
    } else if ('bento' in view) invalid();
  }
  declarationKeys(entitySources, 'integrations.json: entitySources');
  for (const entity of entitySources) {
    if (entity.open === undefined) continue;
    const target = primary(entity.open?.viewKey);
    const operation = manifest.operations.find(entry => entry.key === entity.open?.operationKey);
    if (!target || !operation || ('focus' in entity.open && typeof entity.open.focus !== 'boolean') || (entity.open.focus && target.kind !== 'component') ||
        Object.keys(entity.open).some(key => !['viewKey', 'operationKey', 'focus'].includes(key)) ||
        operation.domainOperationKey !== (entity.open.focus ? 'read' : 'write')) throw new Error('integrations.json: invalid entity target');
  }
  declarationKeys(searchSources, 'integrations.json: searchSources');
  if (searchSources.length > 16) throw new Error('integrations.json: too many search sources');
  for (const source of searchSources) {
    const operation = manifest.operations.find(entry => entry.key === source.readOperation);
    if (!validKey(source.key) || !validKey(source.entitySourceKey) || !entityTarget(source.entitySourceKey) ||
        operation?.domainOperationKey !== 'read' || operation.agent?.staging || !validChoices(source.fields, ['title', 'body']) || !validEnvironments(source.environments) ||
        Object.keys(source).some(key => !['key', 'readOperation', 'entitySourceKey', 'fields', 'environments'].includes(key))) {
      throw new Error(`integrations.json: invalid search source "${source.key}"`);
    }
  }
}

function checkRecordDeclarations(manifest) {
  if (manifest.datasets !== undefined) {
    const list = manifest.datasets;
    if (!Array.isArray(list) || !list.length || list.length > 8 || Buffer.byteLength(JSON.stringify(list)) > 8192)
      throw new Error('manifest/data.json: invalid datasets');
    declarationKeys(list, 'manifest/data.json: datasets');
    for (const dataset of list) {
      const typed = manifest.storage?.types?.find(type => type.key === dataset.collection);
      const open = manifest.collections?.find(type => type.key === dataset.collection);
      const columns = typed?.fields ?? open?.fields?.properties;
      if (!validKey(dataset.key) || dataset.version !== 1 || !!typed === !!open || !columns ||
          Object.keys(dataset).some(key => !['key','collection','version','aggregate','fields'].includes(key)) ||
          (dataset.aggregate !== undefined && typeof dataset.aggregate !== 'boolean') ||
          !Array.isArray(dataset.fields) || !dataset.fields.length || dataset.fields.length > 32 ||
          new Set(dataset.fields).size !== dataset.fields.length || dataset.fields.some(name =>
            typeof name !== 'string' || !name || Buffer.byteLength(name)>128 || name.includes('\0') ||
            !['text','string','integer','boolean','reference','timestamp'].includes(columns[name]?.type)))
        throw new Error('manifest/data.json: invalid dataset');
    }
  }
  for (const key of ['recordSearch', 'recordIndexes']) {
    const entries = manifest[key];
    if (entries === undefined) continue;
    const invalid = () => new Error('manifest/data.json: invalid ' + key);
    if (!Array.isArray(entries) || !entries.length || entries.length > 8 || Buffer.byteLength(JSON.stringify(entries)) > 4096) throw invalid();
    const seen = new Set();
    for (const entry of entries) {
      const collection = entry?.collection;
      const typed = manifest.storage?.types?.find(type => type.key === collection)?.fields;
      const open = manifest.collections?.find(type => type.key === collection)?.fields?.properties;
      const search = key === 'recordSearch';
      const names = search ? entry?.fields : [entry?.field];
      const identity = JSON.stringify([collection, search ? null : entry?.field]);
      if (typeof collection !== 'string' || seen.has(identity) || Object.keys(entry).length !== (search ? 2 : 3) ||
          (!search && !['asc', 'desc'].includes(entry.direction)) || !Array.isArray(names) ||
          !names.length || names.length > 8 || new Set(names).size !== names.length) throw invalid();
      seen.add(identity);
      for (const name of names) {
        if (typeof name !== 'string' || !name || name.includes('\0') || Buffer.byteLength(name) > 128) throw invalid();
        const type = typed?.[name]?.type ?? open?.[name]?.type;
        if (search ? type !== (typed?.[name] ? 'text' : 'string') :
            !['text', 'string', 'integer', 'timestamp', 'boolean', 'reference'].includes(type)) throw invalid();
      }
    }
  }
}

function checkReferences(manifest) {
  checkRecordDeclarations(manifest);
  for (const declaration of [manifest, ...(manifest.entitySources ?? [])]) {
    const tags = declaration.semanticIntents;
    if (tags === undefined) continue;
    if (!Array.isArray(tags) || !tags.length || tags.length + (declaration === manifest ? 0 : declaration.intents?.length ?? 0) > 8 ||
        new Set(tags).size !== tags.length || !tags.every(tag => validKey(tag) && tag.includes('.')))
      throw new Error('manifest/integrations.json: invalid semanticIntents');
  }
  const operations = declarationKeys(manifest.operations, 'manifest/api.json: operations');
  const collections = manifest.collections ?? [];
  declarationKeys(collections, 'manifest/data.json: collections');
  for (const collection of collections) {
    const actions = collection.operations;
    if (!Array.isArray(actions) || actions.length === 0 || new Set(actions).size !== actions.length ||
        actions.some(action => !['list','get','aggregate','search','create','update','delete','restore'].includes(action)) ||
        (actions.includes('search') && !manifest.recordSearch?.some(entry => entry.collection === collection.key))) {
      throw new Error('manifest/data.json: invalid collection operations');
    }
    const generated = actions.some(action => ['create','update','delete','restore'].includes(action)) ? [...actions, 'outcome'] : actions;
    for (const action of generated) {
      const key = (collection.operationPrefix ?? collection.key) + '-' + action;
      if (operations.has(key)) throw new Error(`manifest/data.json: operation "${key}" is already declared`);
      operations.add(key);
    }
  }
  const views = declarationKeys(manifest.views, 'manifest/views.json: views');
  const check = (key, keys, field) => {
    if (!keys.has(key)) throw new Error(`${manifestDirectory}/${field} references unknown key "${key}"`);
  };
  if (manifest.defaultViewKey != null) check(manifest.defaultViewKey, views, 'views.json: defaultViewKey');
  for (const view of manifest.views ?? []) {
    for (const key of view.operations ?? []) check(key, operations, `views.json: ${view.key}.operations`);
    for (const menu of view.menus ?? []) check(menu.operationKey, operations, `views.json: ${view.key}.menus`);
  }
  const apis = manifest.providedApis ?? [];
  if (!Array.isArray(apis) || apis.length > 8) throw new Error('manifest/api.json: expected up to eight API contracts');
  const contractKeys = new Set(), exported = new Set();
  for (const api of apis) {
    if (typeof api?.apiContractKey !== 'string' || contractKeys.has(api.apiContractKey)) {
      throw new Error(`manifest/api.json: invalid or duplicate API contract "${api?.apiContractKey}"`);
    }
    contractKeys.add(api.apiContractKey);
    for (const key of api.operations ?? []) {
      check(key, operations, `api.json: ${api.apiContractKey}.operations`);
      if (exported.has(key)) throw new Error(`manifest/api.json: operation "${key}" is already exported`);
      exported.add(key);
    }
  }
  if (manifest.calendarSource !== undefined) check(manifest.calendarSource, operations, 'integrations.json: calendarSource');
  for (const source of manifest.entitySources ?? []) {
    if (source.describeOperation !== undefined) check(source.describeOperation, operations, `integrations.json: ${source.key}.describeOperation`);
    if (source.open) {
      check(source.open.viewKey, views, `integrations.json: ${source.key}.open.viewKey`);
      check(source.open.operationKey, operations, `integrations.json: ${source.key}.open.operationKey`);
    }
  }
  for (const source of manifest.notificationSources ?? []) {
    check(source.operation, operations, `integrations.json: ${source.key}.operation`);
  }
}

export async function readPluginManifest(root) {
  const manifest = await readObject(join(root, 'plugin.json'));
  displayPaths(manifest);
  if (manifest.format !== 1 || Object.hasOwn(manifest, 'sdk')) throw new Error('plugin.json: expected format 1 without sdk');
  if (!['ecmascript', 'none'].includes(manifest.runtime)) throw new Error('plugin.json: expected a plugin runtime');
  if (typeof manifest.minAppVersion !== 'string' || versionPattern.exec(manifest.minAppVersion)?.[0] !== manifest.minAppVersion) {
    throw new Error('plugin.json: expected minAppVersion in x.y.z or x.y.z-rc.N format');
  }
  if (Object.hasOwn(manifest, 'dataSchemaVersion') && (!Number.isSafeInteger(manifest.dataSchemaVersion) || manifest.dataSchemaVersion < 1)) {
    throw new Error('plugin.json: expected a positive integer dataSchemaVersion');
  }
  const fields = new Set(['format', 'minAppVersion', 'dataSchemaVersion', 'requiredFeatures', 'key', 'version', 'name',
    'description', 'runtime', 'entry', 'appIcon', 'url', 'author', 'readme', 'preview', 'environments', 'files', ...Object.keys(defaults), ...Object.values(sections).flat()]);
  for (const field of Object.keys(manifest)) {
    if (!fields.has(field)) throw new Error(`plugin.json: unexpected field "${field}"`);
  }
  const directory = join(root, manifestDirectory);
  const stat = await lstat(directory).catch(error => {
    if (error.code !== 'ENOENT') throw error;
  });
  if (stat) {
    if (!stat.isDirectory()) throw new Error(`${directory} must be a real directory`);
    for (const [file, fields] of Object.entries(sections)) {
      for (const field of fields) {
        if (Object.hasOwn(manifest, field)) throw new Error(`plugin.json: move "${field}" to ${manifestDirectory}/${file}`);
      }
    }
    for (const file of (await readdir(directory)).sort()) {
      if (!Object.hasOwn(sections, file)) throw new Error(`${manifestDirectory}/${file}: unknown declaration file`);
      const fragment = await readObject(join(directory, file));
      for (const [key, value] of Object.entries(fragment)) {
        if (!sections[file].includes(key)) throw new Error(`${manifestDirectory}/${file}: unexpected field "${key}"`);
        manifest[key] = value;
      }
    }
  }
  for (const [key, value] of Object.entries(defaults)) {
    if (!Object.hasOwn(manifest, key)) manifest[key] = value;
  }
  const knownFeatures = new Set(["sparse-records@1","record-indexes@1","record-aggregate@1","record-search@1","dataset-query@1","entity-summary@1","domain-invalidation@1","bulk-import@1"]);
  if (Object.hasOwn(manifest, 'requiredFeatures') && (!Array.isArray(manifest.requiredFeatures) ||
      !manifest.requiredFeatures.length || new Set(manifest.requiredFeatures).size !== manifest.requiredFeatures.length ||
      manifest.requiredFeatures.some(feature => !knownFeatures.has(feature)))) {
    throw new Error('plugin.json: unsupported requiredFeatures');
  }
  if (Object.hasOwn(manifest, 'retiredFields')) {
    const groups = manifest.retiredFields;
    if (!groups || typeof groups !== 'object' || Array.isArray(groups) || Object.keys(groups).length > 128 ||
        Object.entries(groups).some(([key, fields]) => !/^[a-z][a-z0-9]*([._-][a-z0-9]+)*$/.test(key) || key.length > 126 || key === 'reeflat-attachments' ||
          manifest.storage?.types?.some(type => type.key === key) ||
          !Array.isArray(fields) || !fields.length || fields.length > 256 || new Set(fields).size !== fields.length ||
          fields.some(name => typeof name !== 'string' || !name || name.includes('\0') || Buffer.byteLength(name) > 128 ||
            ['entityId','revision','createdAt','updatedAt','deletedAt'].includes(name)))) {
      throw new Error('manifest/data.json: invalid retiredFields');
    }
  }
  checkReferences(manifest);
  checkPlacement(manifest);
  checkSyncDependencies(manifest);
  return manifest;
}
