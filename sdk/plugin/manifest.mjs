import { lstat, readdir, readFile } from 'node:fs/promises';
import { join } from 'node:path';

export const manifestDirectory = 'manifest';
const versionPattern = /^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})(?:-rc\.([1-9][0-9]{0,8}))?$/;

const sections = {
  'views.json': ['views', 'defaultViewKey', 'maxInstances'],
  'api.json': ['operations', 'providedApis', 'apiDependencies'],
  'data.json': ['storage', 'collections', 'syncDependencies'],
  'settings.json': ['configuration'],
  'services.json': ['intervals'],
  'integrations.json': ['entitySources', 'entitySourceIntents', 'calendarSource', 'notificationSources'],
};
const defaults = {
  views: [], defaultViewKey: null, maxInstances: null,
  operations: [], providedApis: [], apiDependencies: [], dependencies: [], requiredCapabilities: [],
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

function checkSyncDependencies(manifest) {
  const rules = manifest.syncDependencies;
  if (rules === undefined) return;
  const invalid = () => { throw new Error('manifest/data.json: invalid syncDependencies'); };
  if (manifest.runtime === 'static' || !Array.isArray(rules) || rules.length > 64) invalid();
  if (!rules.length) return;
  const types = manifest.storage?.types;
  if (manifest.storage?.format !== 1 || !Array.isArray(types) || types.length > 16 ||
      !Array.isArray(manifest.requiredCapabilities) || !manifest.requiredCapabilities.includes('data.own.write')) invalid();
  const entities = new Map();
  const validKey = key => typeof key === 'string' && key.length <= 128 && /^[a-z][a-z0-9]*([._-][a-z0-9]+)*$/.test(key);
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

function checkReferences(manifest) {
  const operations = declarationKeys(manifest.operations, 'manifest/api.json: operations');
  const collections = manifest.collections ?? [];
  declarationKeys(collections, 'manifest/data.json: collections');
  for (const collection of collections) {
    const actions = collection.operations;
    if (!Array.isArray(actions) || actions.length === 0 || new Set(actions).size !== actions.length ||
        actions.some(action => !['list','get','create','update','delete','restore'].includes(action))) {
      throw new Error('manifest/data.json: invalid collection operations');
    }
    const generated = actions.some(action => action !== 'list' && action !== 'get') ? [...actions, 'outcome'] : actions;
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
  if (manifest.format !== 2 || manifest.sdk !== 1) throw new Error('plugin.json: expected format 2 and sdk 1');
  if (typeof manifest.minAppVersion !== 'string' || versionPattern.exec(manifest.minAppVersion)?.[0] !== manifest.minAppVersion) {
    throw new Error('plugin.json: expected minAppVersion in x.y.z or x.y.z-rc.N format');
  }
  if (Object.hasOwn(manifest, 'dataSchemaVersion') && (!Number.isSafeInteger(manifest.dataSchemaVersion) || manifest.dataSchemaVersion < 1)) {
    throw new Error('plugin.json: expected a positive integer dataSchemaVersion');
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
    checkReferences(manifest);
  }
  for (const [key, value] of Object.entries(defaults)) {
    if (!Object.hasOwn(manifest, key)) manifest[key] = value;
  }
  checkSyncDependencies(manifest);
  return manifest;
}
