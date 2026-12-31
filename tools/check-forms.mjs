import {readdirSync,readFileSync} from "node:fs";
import {createRequire} from "node:module";
import {posix,resolve} from "node:path";
import {fileURLToPath} from "node:url";

const require=createRequire(import.meta.url);
function compiler(){
 let api;
 try{api=require(process.env.REEFLAT_TYPESCRIPT||"typescript");}
 catch(cause){throw new Error("TypeScript 5.9.3 is required offline. Set REEFLAT_TYPESCRIPT to its installed package directory.",{cause});}
 if(api.version!=="5.9.3")throw Error("Expected TypeScript 5.9.3, found "+api.version);
 return api;
}
const ts=compiler();
const primitive="apps/ui/FormControls.tsx";
const owners=new Map([
 ...["Input","Select","Switch","Checkbox","Combobox"].map(name=>[name,primitive]),
 ...["Calendar","DatePicker","TimeField"].map(name=>[name,"apps/ui/DateControls.tsx"]),
 ...["ColorPicker","ColorField","ColorSlider","ColorSwatch","ColorArea"].map(name=>[name,"apps/ui/SharedControls.tsx"])
]);
const sourceExtension=/\.[cm]?[jt]sx?$/;
function production(file){
 return !/(?:\.test\.[cm]?[jt]sx?|Witness\.tsx|\/TextTools\.tsx|\.d\.ts)$/.test(file);
}
function sources(){
 const files=new Map();
 const root=fileURLToPath(new URL("../",import.meta.url));
 function visit(folder){
  for(const item of readdirSync(resolve(root,folder),{withFileTypes:true})){
   const file=folder+"/"+item.name;
   if(item.isDirectory()){
    if(!["dist","node_modules",".nsh"].includes(item.name))visit(file);
   }else if(item.isFile()&&sourceExtension.test(item.name))files.set(file,readFileSync(resolve(root,file),"utf8"));
  }
 }
 visit("apps/ui");
 visit("plugins");
 return files;
}

export function inspectForms(files){
 const graph=new Map(),uses=new Map(),errors=[];
 const modules=new Map([...files.keys()].map(file=>[file.replace(sourceExtension,""),file]));
 for(const [file,source] of files){
  if(/\.test\.[cm]?[jt]sx?$/.test(file)||file.endsWith(".d.ts"))continue;
  const tree=ts.createSourceFile(file,source,ts.ScriptTarget.Latest,true);
  const report=(node,message)=>errors.push(file+":"+(tree.getLineAndCharacterOfPosition(node.getStart(tree)).line+1)+" "+message);
  for(const diagnostic of tree.parseDiagnostics)errors.push(file+" "+ts.flattenDiagnosticMessageText(diagnostic.messageText," "));
  const edges=new Set(),controls=new Map(),native=new Set();
  graph.set(file,edges);
  function edge(node,specifier,names){
   const local=posix.join(posix.dirname(file),specifier).replace(sourceExtension,"");
   const target=specifier.startsWith(".")&&(modules.get(local)??modules.get(local+"/index"));
   if(target){
    edges.add(target);
    if(production(file)&&!production(target))report(node,"production import of a fixture");
   }
   if(file===primitive&&specifier!=="nsh"&&specifier!=="nsh/base"&&target!=="apps/ui/native-appearance.ts"&&target!=="apps/ui/control-colors.ts")report(node,"invalid form dependency "+specifier);
   if(file===primitive&&target==="apps/ui/control-colors.ts"&&(!names.length||names.some(([key])=>key!=="controlColors")))report(node,"only control colors may be read");
   if(file===primitive&&target==="apps/ui/native-appearance.ts"&&(!names.length||names.some(([key])=>key!=="appearanceTokens")))report(node,"only theme tokens may be read");
   for(const [key,binding] of names){
    const owner=owners.get(key);
    if((specifier==="nsh/base"||specifier==="nsh")&&(owner||key==="*"||key==="default")){
     if(file===owner&&specifier==="nsh/base"&&ts.isImportDeclaration(node))native.add(binding);
     else report(node,"unmanaged form import "+key+" from "+specifier);
    }
    if(target===primitive&&owner===primitive)controls.set(binding,key);
   }
  }
  for(const node of tree.statements){
   const imported=ts.isImportDeclaration(node);
   if(imported||ts.isExportDeclaration(node)){
    if(!node.moduleSpecifier||node.isTypeOnly||node.importClause?.isTypeOnly)continue;
    const bindings=imported?node.importClause?.namedBindings:node.exportClause;
    const names=[];
    if(imported&&node.importClause?.name)names.push(["default",node.importClause.name.text]);
    if(bindings&&"elements" in bindings){
     for(const item of bindings.elements)if(!item.isTypeOnly)names.push([(item.propertyName??item.name).text,item.name.text]);
     if(!names.length&&bindings.elements.length)continue;
    }else if(bindings||!imported)names.push(["*","*"]);
    edge(node,node.moduleSpecifier.text,names);
   }else if(ts.isImportEqualsDeclaration(node)&&!node.isTypeOnly&&ts.isExternalModuleReference(node.moduleReference)){
    edge(node,node.moduleReference.expression.text,[["*",node.name.text]]);
   }
  }
  function visit(node){
   if(ts.isCallExpression(node)&&(node.expression.kind===ts.SyntaxKind.ImportKeyword||ts.isIdentifier(node.expression)&&node.expression.text==="require")){
    const value=node.arguments[0];
    if(value&&ts.isStringLiteralLike(value))edge(node,value.text,[["*","*"]]);
    else if(file===primitive)report(node,"unresolved form dependency");
   }
   if(ts.isIdentifier(node)&&native.has(node.text)&&!ts.isImportSpecifier(node.parent)&&!ts.isJsxSelfClosingElement(node.parent)&&!ts.isJsxOpeningElement(node.parent)&&!ts.isJsxClosingElement(node.parent))report(node,"native control must stay inside the wrapper");
   if(ts.isJsxOpeningElement(node)||ts.isJsxSelfClosingElement(node)){
    const name=controls.get(node.tagName.getText(tree));
    if(name&&production(file))uses.set(file,(uses.get(file)??0)+1);
   }
   ts.forEachChild(node,visit);
  }
  visit(tree);
 }
 const themeModules=new Set(["native-appearance","appearance","control-colors","icons","kestrel","language"].map(name=>"apps/ui/"+name+".ts"));
 const visited=new Set();
 function follow(file,path){
  if(path.includes(file)){errors.push("form dependency cycle "+[...path,file].join(" -> "));return;}
  if(file!==primitive&&!themeModules.has(file))errors.push("invalid form dependency "+[...path,file].join(" -> "));
  if(visited.has(file))return;
  visited.add(file);
  for(const dependency of graph.get(file)??[])follow(dependency,[...path,file]);
 }
 follow(primitive,[]);
 if(errors.length)throw Error(errors.join("\n"));
 return Object.fromEntries([...uses].sort());
}

if(process.argv[1]&&resolve(process.argv[1])===fileURLToPath(import.meta.url)){
 const files=sources();
 if(!files.has(primitive))throw Error("Missing "+primitive);
 const counts=inspectForms(files);
 console.log("TypeScript",ts.version,"form controls",Object.values(counts).reduce((a,b)=>a+b,0),"files",Object.keys(counts).length);
 console.log(JSON.stringify(counts));
}
