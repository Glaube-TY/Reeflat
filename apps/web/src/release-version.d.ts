declare module '*/tool/release-version.mjs' {
 export function parseReleaseVersion(version:unknown):{channel:'preview'|'stable';parts:number[]}|null;
 export function compareReleaseVersions(left:string,right:string):number;
}
