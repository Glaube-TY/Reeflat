import {translate,type MessageKey} from '../../../packages/i18n/messages.mts';
import appVersion from '../../../tool/app-version.json' with {type:'json'};
import {compareReleaseVersions,parseReleaseVersion} from '../../../tool/release-version.mjs';
import type {PluginManifestMetadata} from '../../../sdk/plugin/index.js';

export interface ExtensionIssue {
 stage:'parse'|'load'|'migrate'|'run';
 code:string;
}
export interface ExtensionManifest extends Omit<PluginManifestMetadata,'format'|'version'|'name'> {
 format:number;
 kind?:'plugin'|'theme';
 appearance?:{entry:string|null;icons:Record<string,string>}|null;
 runtime?:string;
 key?:string;
 storedDataSchemaVersion?:number;
 issue?:ExtensionIssue;
}

export function themeShape(locale:'zh'|'en',appearance:ExtensionManifest['appearance']){
 if(!appearance)return '';
 return translate(locale,!appearance.entry?'settings.iconsOnlyTheme':Object.keys(appearance.icons).length?'settings.themeWithIcons':'settings.styleOnlyTheme');
}

export function extensionCompatibility(manifest:ExtensionManifest,currentVersion=appVersion.version):ExtensionIssue|undefined {
 const {minAppVersion,format,dataSchemaVersion,storedDataSchemaVersion}=manifest;
 if(manifest.issue?.code==='invalid_manifest'||manifest.issue?.code==='package_reinstall_required')return manifest.issue;
 if(format!==1||Object.hasOwn(manifest,'sdk'))return {stage:'parse',code:'unsupported_format'};
 if(manifest.issue?.code==='min_app_version_missing'||minAppVersion===undefined)return {stage:'parse',code:'min_app_version_missing'};
 if(!parseReleaseVersion(minAppVersion))return {stage:'parse',code:'invalid_min_app_version'};
 if(!parseReleaseVersion(currentVersion)||compareReleaseVersions(currentVersion,minAppVersion)<0)return {stage:'parse',code:'app_version_too_low'};
 const appearance=manifest.runtime==='static'||manifest.kind==='theme';
 if(Object.hasOwn(manifest,'dataSchemaVersion')&&(appearance||typeof dataSchemaVersion!=='number'||!Number.isSafeInteger(dataSchemaVersion)||dataSchemaVersion<1))return {stage:'parse',code:'invalid_manifest'};
 if(!appearance&&storedDataSchemaVersion!==undefined&&storedDataSchemaVersion>(dataSchemaVersion??1))return {stage:'migrate',code:'data_version_too_high'};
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
 package_reinstall_required:'extension.reinstall',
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
 return issue.code==='app_version_too_low'||issue.code==='package_reinstall_required'?reason:stage+' · '+reason;
}
