import {execFile,execFileSync} from 'node:child_process';
import {copyFile,mkdir,readFile,stat,writeFile} from 'node:fs/promises';
import {isAbsolute,join,resolve,toNamespacedPath} from 'node:path';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';
import {writeInstallerBranding} from './installer-branding.mjs';
import {writeDesktopIcon} from './desktop-icon.mjs';
import {appVersion,goVersionFlags} from './app-version.mjs';

const exec=promisify(execFile);
const root=fileURLToPath(new URL('../',import.meta.url));
const desktop=join(root,'apps','desktop');
const target='x86_64-pc-windows-msvc';

function compilerEnvironment(){
 const programFiles=process.env['ProgramFiles(x86)'];
 if(!programFiles)throw Error('Visual Studio Build Tools are required');
 const vswhere=join(programFiles,'Microsoft Visual Studio','Installer','vswhere.exe');
 const installation=execFileSync(vswhere,[
  '-latest','-products','*','-requires','Microsoft.VisualStudio.Component.VC.Tools.x86.x64','-property','installationPath',
 ],{encoding:'utf8',windowsHide:true}).trim();
 if(!installation||!isAbsolute(installation))throw Error('Visual Studio x64 C++ tools are required');
 const script=join(installation,'Common7','Tools','VsDevCmd.bat');
 const output=execFileSync('cmd.exe',['/d','/s','/c','""'+script+'" -arch=x64 -host_arch=x64 >nul && set"'],{
  encoding:'utf8',windowsHide:true,windowsVerbatimArguments:true,
 });
 const environment={};
 for(const line of output.split(/\r?\n/)){
  const equals=line.indexOf('=');
  if(equals>0)environment[line.slice(0,equals)]=line.slice(equals+1);
 }
 return environment;
}

export function tauriBuildEnvironment(scratch){
 const env={...process.env,...compilerEnvironment(),RUSTUP_TOOLCHAIN:process.env.RUSTUP_TOOLCHAIN??'stable',CARGO_TARGET_DIR:join(scratch,'cargo-target'),CARGO_HOME:join(scratch,'cargo-home')};
 const pathKeys=Object.keys(env).filter(key=>key.toUpperCase()==='PATH');
 const inherited=env[pathKeys.at(-1)]??'';
 for(const key of pathKeys)delete env[key];
 env.Path=[join(process.env.USERPROFILE,'.cargo','bin'),resolve(process.execPath,'..'),inherited].join(';');
 return env;
}

async function toolPath(local,fallback){
 try{await stat(local);return local;}catch(error){if(error.code!=='ENOENT')throw error;}
 return fallback;
}

export async function buildDesktop(scratch,application,lock,installer){
 const versionDirectory=join(root,'.tooling','platform');
 const npm=await toolPath(join(versionDirectory,'npm-'+lock.npm,'node_modules','npm','bin','npm-cli.js'),process.env.npm_execpath);
 if(!npm)throw Error('Use npm '+lock.npm);
 const go=await toolPath(join(versionDirectory,'go-'+lock.go,'go','bin','go.exe'),'go');
 const web=join(scratch,'web');
 const assets=join(scratch,'assets');
 const release=join(scratch,'cargo-target',target,'release');
 const env=tauriBuildEnvironment(scratch);
 const options={cwd:root,env,windowsHide:true,maxBuffer:8*1024*1024};
 const run=(file,args,override={})=>exec(file,args,{...options,...override});
 const [nodePackageVersion,goVersion,rustVersion]=await Promise.all([
  run(process.execPath,[npm,'--version']),
  run(go,['version']),
  run('rustc',['--version']),
 ]);
 if(nodePackageVersion.stdout.trim()!==lock.npm)throw Error('Use npm '+lock.npm);
 if(goVersion.stdout.trim()!=='go version go'+lock.go+' windows/amd64')throw Error('Use Go '+lock.go);
 if(!rustVersion.stdout.startsWith('rustc '+lock.rust+' '))throw Error('Use Rust '+lock.rust);

 await mkdir(assets,{recursive:true});
 await run(process.execPath,['tool/build-icons.mjs','--check']);
 await run(process.execPath,['tool/build-platform-builtins.mjs','--check']);
 await run(process.execPath,['tool/i18n-build.mjs','--check']);
 await run(process.execPath,['tool/build-emoji.mjs']);
 const vite=join(root,'node_modules','vite','bin','vite.js');
 const buildWeb=run(process.execPath,[vite,'build','--outDir',web,'--emptyOutDir'],{cwd:join(root,'apps','web')});
 const sidecar=join(assets,'reeflat-kernel-'+target+'.exe');
 const buildKernel=run(go,['build','-trimpath','-ldflags=-s -w -H=windowsgui '+goVersionFlags,'-o',sidecar,'./cmd/reeflat-kernel'],{
  cwd:join(root,'kernel'),env:{...env,GOTOOLCHAIN:'local'},
 });
 const results=await Promise.allSettled([buildWeb,buildKernel,writeDesktopIcon(join(assets,'reeflat.ico'))]);
 for(const result of results)if(result.status==='rejected')throw result.reason;
 const kernelVersion=await run(sidecar,['--version']);
 if(kernelVersion.stdout.trim()!=='Reeflat '+appVersion.version+' ('+appVersion.channel+')')throw Error('Unexpected kernel build version');

 const entry=join(web,'index.html');
 const document=await readFile(entry,'utf8');
 const entryPolicy=/^[ \t]*<meta http-equiv="Content-Security-Policy"[^\r\n]*\r?\n/m;
 if(!entryPolicy.test(document))throw Error('Missing workbench content security policy');
 await writeFile(entry,document.replace(entryPolicy,''));
 const configPath=join(scratch,'tauri-build.json');
 const config={build:{frontendDist:toNamespacedPath(web)},bundle:{externalBin:[join(assets,'reeflat-kernel')],icon:[join(assets,'reeflat.ico')]}};
 if(installer){
  await writeInstallerBranding(assets);
  config.identifier='app.reeflat.desktop';
  config.productName='Reeflat';
  config.mainBinaryName='Reeflat';
  Object.assign(config.bundle,{active:true,targets:['nsis'],createUpdaterArtifacts:true,licenseFile:join(root,'LICENSE'),
   resources:{[join(web,'licenses')]:'licenses'},windows:{webviewInstallMode:{type:'downloadBootstrapper',silent:true},
    nsis:{installMode:'currentUser',languages:['SimpChinese','English'],displayLanguageSelector:false,
     installerIcon:join(assets,'reeflat.ico'),headerImage:join(assets,'nsis-header.bmp'),sidebarImage:join(assets,'nsis-sidebar.bmp'),
     template:join(desktop,'src-tauri','nsis','installer.nsi'),installerHooks:join(desktop,'src-tauri','installer.nsh')}}});
 }
 await writeFile(configPath,JSON.stringify(config));
 const tauriCli=join(root,'node_modules','@tauri-apps','cli','tauri.js');
 await run(process.execPath,[tauriCli,'build',...(installer?[]:['--no-bundle']),'--target',target,'--config',configPath,'--','--locked'],{cwd:desktop});
 await copyFile(join(release,installer?'Reeflat.exe':'reeflat-tauri.exe'),join(application,installer?'Reeflat.exe':'ReeflatDev.exe'));
 await copyFile(join(release,'reeflat-kernel.exe'),join(application,'reeflat-kernel.exe'));
 return {web,sidecar,icon:join(assets,'reeflat.ico'),nsis:join(release,'bundle','nsis')};
}
