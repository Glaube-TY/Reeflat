import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {copyFile,cp,mkdir,readFile,writeFile,stat} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {join,resolve,dirname,delimiter} from 'node:path';
import {fileURLToPath} from 'node:url';
import {buildOutput} from './build-output.mjs';
import {accountService} from './account-service.mjs';
import {appVersion,goVersionFlags,syncAppVersion} from './app-version.mjs';

const exec=promisify(execFile),root=resolve(dirname(fileURLToPath(import.meta.url)),'..');
const androidABI='arm64-v8a';
const quote=value=>"'"+value.replaceAll("'","''")+"'";

async function buildAndroid(){
 const release=process.argv[2]==='--release';
 if(process.argv.length!==(release?3:2))throw Error('Use build:android or build:android -- --release');
 const lock=JSON.parse(await readFile(join(root,'tool/platform-toolchain.json'),'utf8'));
 if(process.versions.node!==lock.node)throw Error('Use Node '+lock.node);
 await syncAppVersion();
 const npm=join(root,'.tooling/platform/npm-'+lock.npm,'node_modules/npm/bin/npm-cli.js');
 const go=join(root,'.tooling/platform/go-'+lock.go,'go/bin/go.exe');
 const java=process.env.JAVA_HOME??join(root,'.tooling/platform/jdk-21/jdk-21.0.13+9');
 const sdk=process.env.ANDROID_HOME??process.env.ANDROID_SDK_ROOT;
 const ndk=process.env.ANDROID_NDK_HOME??join(root,'.tooling/platform/ndk-r30/android-ndk-r30');
 if(!sdk||!process.env.GRADLE_HOME)throw Error('Set ANDROID_HOME and GRADLE_HOME for the Android build');
 const env={...process.env,JAVA_HOME:java,ANDROID_HOME:sdk,ANDROID_NDK_HOME:ndk,GOTOOLCHAIN:'local',
  GOPATH:join(root,'.tooling/platform/go-work'),GOBIN:join(root,'.tooling/platform/go-bin'),
  GOMODCACHE:join(root,'.tooling/platform/go-mod'),GOCACHE:join(root,'.tooling/platform/go-cache'),GOMAXPROCS:process.env.GOMAXPROCS??'2'};
 const systemPath=process.env.PATH??process.env.Path??'';
 for(const key of Object.keys(env))if(key.toLowerCase()==='path')delete env[key];
 env.PATH=[dirname(process.execPath),dirname(go),env.GOBIN,join(java,'bin'),systemPath].join(delimiter);
 const options={cwd:root,env,windowsHide:true,maxBuffer:20*1024*1024};
 if((await exec(process.execPath,[npm,'--version'],options)).stdout.trim()!==lock.npm)throw Error('Pinned npm is required');
 if(!(await exec(go,['version'],options)).stdout.includes('go'+lock.go+' '))throw Error('Pinned Go is required');
 if(!(await readFile(join(ndk,'source.properties'),'utf8')).includes('Pkg.Revision = '+lock.android.ndk))throw Error('Pinned NDK is required');
 if(!(await exec(join(java,'bin/javac.exe'),['-version'],options)).stdout.includes('21.'))throw Error('Java 21 is required');
 const head=(await exec('git',['rev-parse','HEAD'],options)).stdout.trim();
 const platform=release?'android-release':'android';
 await buildOutput(platform,(application,work)=>assembleAndroid(application,work,{platform,release,npm,go,java,env,options,head,sdk}));
 console.log('Android build: build/'+platform+'/reeflat.apk');
}

async function assembleAndroid(application,work,{platform,release,npm,go,java,env,options,head,sdk}){
 const assets=join(work,'assets'),aar=join(work,'reeflat-kernel.aar');await mkdir(assets);
 console.log('[1/4] Building the shared Web UI and bundled modules...');
 await exec(process.execPath,['tool/build-icons.mjs','--check'],options);
 await exec(process.execPath,[npm,'run','build:web'],options);
 await exec(process.execPath,['tool/build-platform-builtins.mjs','--write'],options);
 await cp(join(root,'apps/web/build'),join(assets,'public'),{recursive:true});
 await writeFile(join(assets,'capacitor.config.json'),JSON.stringify({appId:'app.reeflat.mobile',appName:'Reeflat',webDir:'public',
  loggingBehavior:'none',server:{hostname:'localhost',androidScheme:'https'},android:{useLegacyBridge:false,allowMixedContent:false},
  plugins:{SystemBars:{insetsHandling:'disable'}}}));
 await writeFile(join(assets,'capacitor.plugins.json'),'[]');
 console.log('[2/4] Binding the current Go kernel for arm64...');
 await mkdir(join(env.GOPATH,'pkg/gomobile'),{recursive:true});await mkdir(env.GOBIN,{recursive:true});
 const kernel={...options,cwd:join(root,'kernel')};
 const gomobile=join(work,'gomobile.exe');
 await exec(go,['build','-o',join(env.GOBIN,'gobind.exe'),'golang.org/x/mobile/cmd/gobind'],kernel);
 await exec(go,['build','-o',gomobile,'golang.org/x/mobile/cmd/gomobile'],kernel);
 await exec(gomobile,['bind','-target=android/arm64','-androidapi=24','-javapkg=app.reeflat.kernel','-trimpath','-ldflags=-s -w '+goVersionFlags,'-o',aar,'./mobile'],kernel);
 console.log('[3/4] Building the Capacitor Android app...');
 const gradle=join(env.GRADLE_HOME,'bin/gradle.bat');
 const gradleOutput=join(work,'gradle');
 const variant=release?'release':'debug';
 const args=[release?'assembleRelease':'assembleDebug','--no-daemon','--max-workers=2','--project-cache-dir',join(work,'gradle-cache'),
  '-PreeflatAssets='+assets,'-PreeflatKernel='+aar,'-PreeflatBuildDir='+gradleOutput];
 await exec('pwsh.exe',['-NoLogo','-NoProfile','-Command','& '+quote(gradle)+' '+args.map(quote).join(' ')],{...options,cwd:join(root,'apps/android')});
 const apk=join(gradleOutput,'app/outputs/apk',variant,'app-'+variant+'.apk');
 if((await stat(apk)).size<5*1024*1024)throw Error('Incomplete APK');
 const archive=new Set((await exec(join(java,'bin/jar.exe'),['tf',apk],options)).stdout.split(/\r?\n/));
 const nativeLibraries=[...archive].filter(name=>name.startsWith('lib/')&&name.endsWith('.so'));
 if(!nativeLibraries.includes('lib/'+androidABI+'/libgojni.so')||nativeLibraries.some(name=>!name.startsWith('lib/'+androidABI+'/')))throw Error('Unexpected APK native libraries');
 const emoji=JSON.parse(await readFile(join(assets,'public/_reeflat-emoji/manifest.json'),'utf8'));
 if(emoji.count<2500||Object.keys(emoji.sha256).length!==emoji.count||Object.keys(emoji.sha256).some(name=>!archive.has('assets/public/_reeflat-emoji/'+name)))throw Error('APK emoji resources are incomplete');
 const hashes={};
 for(const [name,file]of [['reeflat.apk',apk],['kernel.aar',aar],['web/index.html',join(assets,'public/index.html')]])hashes[name]=createHash('sha256').update(await readFile(file)).digest('hex');
 if(release){
  const mapping=join(gradleOutput,'app/outputs/mapping/release/mapping.txt');
  if(!(await stat(mapping)).size)throw Error('Missing R8 mapping');
  await cp(mapping,join(application,'mapping.txt'));
  const buildTools=join(sdk,'build-tools','36.0.0');
  const badging=(await exec(join(buildTools,'aapt.exe'),['dump','badging',apk],options)).stdout;
  if(badging.includes('application-debuggable')||!badging.includes("package: name='app.reeflat.mobile' versionCode='"+appVersion.androidVersionCode+"' versionName='"+appVersion.version+"'"))
   throw Error('Unexpected release APK identity');
  await exec('pwsh.exe',['-NoLogo','-NoProfile','-Command','& '+quote(join(buildTools,'apksigner.bat'))+' verify '+quote(apk)],options);
 }
 await copyFile(apk,join(application,'reeflat.apk'));
 const dirty=!!(await exec('git',['status','--porcelain'],options)).stdout.trim();
 console.log('[4/4] Installing Android build output...');
 return {platform,release,version:appVersion.version,versionCode:appVersion.androidVersionCode,channel:appVersion.channel,artifact:'reeflat.apk',
  sourceCommit:head,sourceDirty:dirty,builtAt:new Date().toISOString(),status:'built',abis:[androidABI],minSdk:24,
  accountConfigured:true,accountOrigin:accountService,sha256:hashes};
}

buildAndroid().catch(error=>{console.error('Android build failed:',error.stderr?.trim()||error.message);process.exitCode=1;});
