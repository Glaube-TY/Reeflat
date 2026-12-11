const versionPattern = /^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})(?:-rc\.([1-9][0-9]{0,8}))?$/;

export function parseReleaseVersion(version) {
 if (typeof version !== 'string') return null;
 const match = versionPattern.exec(version);
 if (!match || match[0] !== version) return null;
 return {channel: match[4] ? 'preview' : 'stable', parts: [Number(match[1]), Number(match[2]), Number(match[3]), Number(match[4] ?? 1000000000)]};
}

export function compareReleaseVersions(left, right) {
 const candidate = parseReleaseVersion(left);
 const current = parseReleaseVersion(right);
 if (!candidate || !current) throw Error('Invalid release version');
 for (let index = 0; index < candidate.parts.length; index++) {
  const difference = candidate.parts[index] - current.parts[index];
  if (difference) return Math.sign(difference);
 }
 return 0;
}

export function releaseAssetNames(version) {
 if (!parseReleaseVersion(version)) throw Error('Invalid release version');
 const prefix = 'Reeflat_' + version;
 return {
  setup: prefix + '_x64-setup.exe',
  signature: prefix + '_x64-setup.exe.sig',
  portable: prefix + '_x64-portable.zip',
  apk: prefix + '_arm64-v8a.apk',
  manifest: 'latest.json',
  checksums: 'SHA256SUMS.txt',
 };
}
