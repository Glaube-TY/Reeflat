import {execFileSync} from "node:child_process";
import {createHash} from "node:crypto";
import {copyFileSync,cpSync,lstatSync,mkdirSync,readFileSync,readdirSync,writeFileSync} from "node:fs";
import {isAbsolute,join,relative,sep} from "node:path";
import {fileURLToPath} from "node:url";

const project=fileURLToPath(new URL("../",import.meta.url));
const flags=process.argv.slice(2);
const release=flags[0]==="--release",dev=!release;
if(process.platform!=="win32"||flags.length>1||flags.length===1&&!release&&flags[0]!=="--development")throw Error("Use build:windows [--release] on Windows");
const required=(name)=>{
 const value=process.env[name];
 if(!value||!isAbsolute(value)||/["$\r\n]/.test(value))throw Error(name+" must be an absolute path");
 return value;
};
const output=required("REEFLAT_WINDOWS_OUTPUT");
const nsis=required("REEFLAT_NSIS");
const version=/^version = "([0-9]+\.[0-9]+\.[0-9]+(?:-rc\.[0-9]+)?)"$/m.exec(readFileSync(join(project,"Cargo.toml"),"utf8"))?.[1];
if(!version)throw Error("Invalid workspace version");
execFileSync(process.execPath,["tools/theme.mjs","--check"],{cwd:project,stdio:"inherit",windowsHide:true});
execFileSync(process.execPath,["tools/check-forms.mjs"],{cwd:project,stdio:"inherit",windowsHide:true});
mkdirSync(output);
const run=(program,args,env=process.env)=>execFileSync(program,args,{cwd:project,env,stdio:"inherit",windowsHide:true});
run(required("REEFLAT_NSH"),["build","apps/ui","-o","apps/ui/dist/native"]);
run(process.execPath,["tools/emoji/build.mjs","apps/ui/dist/native"]);
const assets=join(project,"apps/ui/dist/native/assets");
const hash=createHash("sha256");
const inventory=(directory)=>{
 for(const name of readdirSync(directory).sort()){
  const entry=join(directory,name);
  const info=lstatSync(entry);
  if(info.isSymbolicLink())throw Error("Invalid asset: "+relative(assets,entry));
  if(info.isDirectory())inventory(entry);
  else if(info.isFile()){
   const key=relative(assets,entry).split(sep).join("/");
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
cpSync(assets,assetsOut,{recursive:true,errorOnExist:true,force:false});
mkdirSync(join(bundle,"licenses"));
for(const [original,filename] of [["LICENSE","Reeflat.txt"],["LICENSE-NSH","NSH.txt"],["apps/ui/messages/EMOJI_LICENSES.txt","Emoji.txt"],["crates/reeflat-runner/LICENSE.fastSchema","fastSchema.txt"],["crates/reeflat-runner/LICENSE.quickjs","QuickJS.txt"],["crates/reeflat-sync/src/docs/LICENSE","Swagger UI.txt"]]){
 copyFileSync(join(project,original),join(bundle,"licenses",filename));
}
const stem=name+"_"+version+"_x64";
const setup=join(output,stem+"-setup.exe");
run(nsis,["/V3","/DAPP="+name,"/DVERSION="+version,"/DOUTPUT="+setup,"/DPAYLOAD="+bundle,"/DASSETS="+assetDirectory,"/DEDITION="+(dev?"development":"release"),join(project,"apps/desktop/installer.nsi")]);
const zip=join(output,stem+"-portable.zip");
run("tar.exe",["-a","-cf",zip,"-C",bundle,name+".exe",assetDirectory,"licenses"]);
const checksum=(file)=>createHash("sha256").update(readFileSync(file)).digest("hex");
writeFileSync(join(output,"SHA256SUMS.txt"),[setup,zip].map(file=>checksum(file)+"  "+relative(output,file)).join("\n")+"\n",{flag:"wx"});
writeFileSync(join(output,"build-info.json"),JSON.stringify({
 version,edition:dev?"development":"release",commit:execFileSync("git.exe",["rev-parse","HEAD"],{cwd:project,encoding:"utf8"}).trim(),
 sourceDirty:execFileSync("git.exe",["status","--porcelain"],{cwd:project,encoding:"utf8"}).trim()!=="",
 app:name,executableSha256:checksum(application),assetSha256:digest,assetDirectory,setupSha256:checksum(setup),portableSha256:checksum(zip),signed:false
},null,2)+"\n",{flag:"wx"});
