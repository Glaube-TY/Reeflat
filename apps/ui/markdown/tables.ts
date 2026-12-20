import {markdownBlocks} from './structure';
import {replaceSource, type Change} from './source';
export interface MarkdownTable {from:number;to:number;rows:string[][];align:('left'|'center'|'right'|'none')[]}
export function tableCells(line:string):string[]{
 const cells:string[]=[];let start=0,lastPipe=-1;
 for(let i=0;i<line.length;i++){if(line[i]==='\\'){i++;continue;}if(line[i]==='|'){lastPipe=i;cells.push(line.slice(start,i).trim());start=i+1;}}
 cells.push(line.slice(start).trim());if(/^\s*\|/.test(line))cells.shift();if(lastPipe>=0&&!line.slice(lastPipe+1).trim())cells.pop();return cells;
}

export function tableCellAt(source:string,position:number){
  const table=markdownTables(source).find(row=>row.from<=position&&position<=row.to);
  if(!table)return;
  const lines=source.slice(table.from,table.to).split("\n");
  let relative=position-table.from,line=0;
  while(line<lines.length-1&&relative>lines[line].length){relative-=lines[line].length+1;line++;}
  if(line===1)return;
  const content=lines[line],leading=/^\s*\|/.test(content);
  let column=leading?-1:0;
  for(let index=0;index<relative;index++){
    if(content[index]==="\\"){index++;continue;}
    if(content[index]==="|")column++;
  }
  return {from:table.from,row:line===0?0:line-1,column:Math.max(0,Math.min(column,table.align.length-1))};
}

export type TableAction='row-before'|'row-after'|'row-delete'|'column-before'|'column-after'|'column-delete'|'left'|'center'|'right'|'none';
export function tableMarkdown(table:MarkdownTable){return [table.rows[0],table.align.map(align=>align==='center'?':---:':align==='left'?':---':align==='right'?'---:':'---'),...table.rows.slice(1)].map(row=>'| '+row.join(' | ')+' |').join('\n');}
export function markdownTables(source:string):MarkdownTable[] {
 return markdownBlocks(source).filter(span=>span.kind==="table").flatMap(span=>{
   const lines=span.source.split("\n"), header=tableCells(lines[0]), separators=tableCells(lines[1]??"");
   if(!header.length||header.length>32||lines.length>258||header.length!==separators.length)return [];
   const align:MarkdownTable["align"]=separators.map(cell=>cell.startsWith(":")&&cell.endsWith(":")?"center":cell.startsWith(":")?"left":cell.endsWith(":")?"right":"none");
   return [{from:span.from,to:span.to,align,rows:[header,...lines.slice(2).map(tableCells)].map(row=>Array.from({length:header.length},(_,index)=>row[index]??""))}];
 });
}
export function changeTable(source:string, from:number, row:number, column:number, action:TableAction|"cell", value?:string):Change|undefined {
 const table=markdownTables(source).find(candidate=>candidate.from===from);
 if(!table||!table.rows[row]||column<0||column>=table.align.length)return undefined;
 if(action==='cell'){if(value===undefined||/[\r\n]/.test(value))return undefined;table.rows[row][column]=value.replace(/(\\*)\|/g,(match,slashes:string)=>slashes.length%2?match:slashes+'\\|');}
 else if(action==='row-before'||action==='row-after'){if(table.rows.length>=257)return undefined;table.rows.splice(Math.max(1,row+(action==='row-after'?1:0)),0,table.align.map(()=>''));}
 else if(action==='row-delete'){if(row===0||table.rows.length<=2)return undefined;table.rows.splice(row,1);}
 else if(action==='column-before'||action==='column-after'){if(table.align.length>=32)return undefined;const at=column+(action==='column-after'?1:0);table.align.splice(at,0,'none');for(const cells of table.rows)cells.splice(at,0,'');}
 else if(action==='column-delete'){if(table.align.length<=1)return undefined;table.align.splice(column,1);for(const cells of table.rows)cells.splice(column,1);}
 else if(['left','center','right','none'].includes(action))table.align[column]=action as MarkdownTable['align'][number];else return undefined;
 return replaceSource(source,table.from,table.to,tableMarkdown(table),table.from);
}
