import {translate,type MessageKey} from '../../../packages/i18n/messages.mts';
import appVersion from '../../../tool/app-version.json' with {type:'json'};
import {compareReleaseVersions,parseReleaseVersion} from '../../../tool/release-version.mjs';
import type {PluginManifestMetadata} from '../../../sdk/plugin/index.js';

export interface ExtensionIssue {
 stage:'parse'|'load'|'migrate'|'run';
 code:string;
}
export interface ExtensionManifest extends PluginManifestMetadata {
 key?:string;
 storedDataSchemaVersion?:number;
 issue?:ExtensionIssue;
}

export function extensionCompatibility(manifest:ExtensionManifest,currentVersion=appVersion.version):ExtensionIssue|undefined {
 const {minAppVersion,format,dataSchemaVersion,storedDataSchemaVersion}=manifest;
 if(manifest.issue?.code==='invalid_manifest')return manifest.issue;
 if(manifest.issue?.code==='min_app_version_missing'||minAppVersion===undefined)return {stage:'parse',code:'min_app_version_missing'};
 if(!parseReleaseVersion(minAppVersion))return {stage:'parse',code:'invalid_min_app_version'};
 if(!parseReleaseVersion(currentVersion)||compareReleaseVersions(currentVersion,minAppVersion)<0)return {stage:'parse',code:'app_version_too_low'};
 if(format!==3||manifest.sdk!==2)return {stage:'parse',code:'unsupported_format'};
 if(dataSchemaVersion!=null&&(!Number.isSafeInteger(dataSchemaVersion)||dataSchemaVersion<0))return {stage:'parse',code:'invalid_manifest'};
 if(storedDataSchemaVersion!==undefined&&storedDataSchemaVersion>(dataSchemaVersion??0))return {stage:'migrate',code:'data_version_too_high'};
 return manifest.issue;
}

const stages={parse:'extension.parse',load:'extension.load',migrate:'extension.migrate',run:'extension.run'} as const;
const reasons:Record<string,MessageKey>={
 min_app_version_missing:'extension.missingMinimum',
 invalid_min_app_version:'extension.invalidMinimum',
 app_version_too_low:'extension.upgradeApp',
 unsupported_format:'extension.unsupportedFormat',
 invalid_manifest:'extension.invalidManifest',
 data_version_too_high:'extension.upgradePlugin',
 migration_required:'extension.migrationRequired',
 load_failed:'extension.loadFailed',
 dependency_unavailable:'extension.dependencyUnavailable',
 runtime_failed:'extension.runFailed',
 extension_timeout:'extension.timeout',
};

export function extensionIssueMessage(locale:'zh'|'en',manifest:ExtensionManifest) {
 const issue=extensionCompatibility(manifest);
 if(!issue)return;
 const stage=translate(locale,stages[issue.stage]);
 const reason=translate(locale,Object.hasOwn(reasons,issue.code)?reasons[issue.code]:'extension.isolated',[manifest.minAppVersion]);
 return stage+' · '+reason;
}
