import {execFileSync} from "node:child_process";
import {isAbsolute} from "node:path";

export const nsh = process.env.REEFLAT_NSH;
if (!nsh || !isAbsolute(nsh) || /["$\r\n]/.test(nsh) ||
    execFileSync(nsh, ["--version"], {encoding:"utf8", windowsHide:true}).trim() !== "nsh 0.12.0 (7b4d3a7)") {
  throw Error("Set REEFLAT_NSH to the absolute path of NSH 0.12.0");
}

export function checkNshAsset(name) {
  if (/^(?:nsh-updater|nsh-extensions)\.json$|\.nshpkg$/i.test(name)) throw Error("Unexpected NSH update asset: "+name);
}
