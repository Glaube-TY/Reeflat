import {execFileSync} from "node:child_process";
import {createHash} from "node:crypto";
import {copyFileSync,cpSync,lstatSync,mkdirSync,readFileSync,readdirSync,writeFileSync} from "node:fs";
import {isAbsolute,join,relative,sep} from "node:path";
import {fileURLToPath} from "node:url";
import {checkNshAsset,nsh} from "./nsh.mjs";

const project=fileURLToPath(new URL("../",import.meta.url));
const flags=process.argv.slice(2);
const release=flags[0]==="--release",dev=!release;
if(process.platform!=="win32"||flags.length>1||flags.length===1&&!release&&flags[0]!=="--development")throw Error("Use build:windows [--release] on Windows");
const required=(name)=>{
 const value=process.env[name];
 if(!value||!isAbsolute(value)||/["$\r\n]/.test(value))throw Error(name+" must be an absolute path");
 return value;
};
if(release&&Object.keys(process.env).some(key=>/^REEFLAT_(?:SPACE$|PREVIEW_|MARKET_PREVIEW_)/i.test(key)))throw Error("Development override in release");
const signer=release&&process.env.REEFLAT_AUTHENTICODE?required("REEFLAT_AUTHENTICODE"):null;
const output=required("REEFLAT_WINDOWS_OUTPUT");
const nsis=required("REEFLAT_NSIS");
const version=/^version = "([0-9]+\.[0-9]+\.[0-9]+(?:-rc\.[0-9]+)?)"$/m.exec(readFileSync(join(project,"Cargo.toml"),"utf8"))?.[1];
if(!version)throw Error("Invalid workspace version");
execFileSync(process.execPath,["tools/theme.mjs","--check"],{cwd:project,stdio:"inherit",windowsHide:true});
execFileSync(process.execPath,["tools/check-forms.mjs"],{cwd:project,stdio:"inherit",windowsHide:true});
mkdirSync(output);
const run=(program,args,env=process.env)=>execFileSync(program,args,{cwd:project,env,stdio:"inherit",windowsHide:true});
run(nsh,["build","apps/ui","-o","apps/ui/dist/native"]);
run(process.execPath,["tools/emoji/build.mjs","apps/ui/dist/native"]);
const assets=join(project,"apps/ui/dist/native/assets");
const installedFiles=[],installedFolders=[];
let installedBytes=0;
const hash=createHash("sha256");
const inventory=(directory)=>{
 for(const name of readdirSync(directory).sort()){
  checkNshAsset(name);
  const entry=join(directory,name);
  const info=lstatSync(entry);
  if(info.isSymbolicLink())throw Error("Invalid asset: "+relative(assets,entry));
  if(/["$\\\r\n]/.test(name))throw Error("Invalid installer path");
  if(info.isDirectory()){
   installedFolders.push(relative(assets,entry));
   inventory(entry);
  }
  else if(info.isFile()){
   const key=relative(assets,entry).split(sep).join("/");
   installedFiles.push(relative(assets,entry));
   installedBytes+=info.size;
   hash.update(JSON.stringify([key,info.size])).update(readFileSync(entry));
  }else throw Error("Asset must be a file");
 }
};
inventory(assets);
const digest=hash.digest("hex");
const assetDirectory="assets-"+digest.slice(0,24);
const env={...process.env,REEFLAT_DESKTOP_ASSET_DIRECTORY:assetDirectory};
run("cargo.exe",["build","--locked","--offline","-p","reeflat-desktop","--bin","reeflat-desktop",...(dev?[]:["--release"])],env);
const name=dev?"ReeflatDev":"Reeflat";
const target=env.CARGO_TARGET_DIR||join(project,"target");
if(!isAbsolute(target))throw Error("CARGO_TARGET_DIR must be absolute");
const bundle=join(output,"payload");
mkdirSync(bundle);
const application=join(bundle,name+".exe");
const assetsOut=join(bundle,assetDirectory);
copyFileSync(join(target,dev?"debug":"release","reeflat-desktop.exe"),application);
if(signer)run(signer,[application]);
installedBytes+=lstatSync(application).size+digest.length;
cpSync(assets,assetsOut,{recursive:true,errorOnExist:true,force:false});
mkdirSync(join(bundle,"licenses"));
for(const [original,filename] of [["LICENSE","Reeflat.txt"],["LICENSE-NSH","NSH.txt"],["apps/ui/messages/EMOJI_LICENSES.txt","Emoji.txt"],["crates/reeflat-runner/LICENSE.fastSchema","fastSchema.txt"],["crates/reeflat-runner/LICENSE.quickjs","QuickJS.txt"],["crates/reeflat-sync/src/docs/LICENSE","Swagger UI.txt"]]){
 copyFileSync(join(project,original),join(bundle,"licenses",filename));
 installedBytes+=lstatSync(join(bundle,"licenses",filename)).size;
}
const removal=join(output,"remove.nsh");
const under=(key)=>'"$INSTDIR\\'+key+'"';
const instructions=[];
for(const folder of [assetDirectory,...installedFolders.map(key=>assetDirectory+"\\"+key),"licenses"]){
 instructions.push('!insertmacro CheckDirectory '+under(folder));
}
for(const key of installedFiles)instructions.push("Delete "+under(assetDirectory+"\\"+key));
for(const key of installedFolders.reverse())instructions.push("RMDir "+under(assetDirectory+"\\"+key));
for(const key of readdirSync(join(bundle,"licenses")))instructions.push("Delete "+under("licenses\\"+key));
writeFileSync(removal,instructions.join("\n")+"\n",{flag:"wx"});
const stem=name+"_"+version+"_x64";
const setup=join(output,stem+"-setup.exe");
run(nsis,["/V3","/INPUTCHARSET","UTF8","/DAPP="+name,"/DVERSION="+version,"/DOUTPUT="+setup,"/DPAYLOAD="+bundle,"/DASSETS="+assetDirectory,"/DDIGEST="+digest,"/DREMOVAL="+removal,"/DAPP_KIB="+Math.ceil(installedBytes/1024),"/DEDITION="+(dev?"development":"release"),join(project,"apps/desktop/installer.nsi")]);
if(signer)run(signer,[setup]);
const zip=join(output,stem+"-portable.zip");
run("tar.exe",["-a","-cf",zip,"-C",bundle,name+".exe",assetDirectory,"licenses"]);
const checksum=(file)=>createHash("sha256").update(readFileSync(file)).digest("hex");
writeFileSync(join(output,"SHA256SUMS.txt"),[setup,zip].map(file=>checksum(file)+"  "+relative(output,file)).join("\n")+"\n",{flag:"wx"});
writeFileSync(join(output,"build-info.json"),JSON.stringify({
 version,edition:dev?"development":"release",commit:execFileSync("git.exe",["rev-parse","HEAD"],{cwd:project,encoding:"utf8"}).trim(),
 sourceDirty:execFileSync("git.exe",["status","--porcelain"],{cwd:project,encoding:"utf8"}).trim()!=="",
 app:name,executableSha256:checksum(application),assetSha256:digest,assetDirectory,setupSha256:checksum(setup),portableSha256:checksum(zip),signed:!!signer
},null,2)+"\n",{flag:"wx"});
