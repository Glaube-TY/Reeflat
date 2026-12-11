import {EditorSelection,type StateCommand} from '@codemirror/state';
import {isolateHistory} from '@codemirror/commands';
import {structureParser} from './structure.ts';
// shortcut: visual tools cover root tables up to 32 columns/256 body rows; use source for larger or nested tables.
export interface MarkdownTable {from:number;to:number;rows:string[][];align:('left'|'center'|'right'|'none')[]}
export function tableCells(line:string):string[]{
 const cells:string[]=[];let start=0,lastPipe=-1;
 for(let i=0;i<line.length;i++){if(line[i]==='\\'){i++;continue;}if(line[i]==='|'){lastPipe=i;cells.push(line.slice(start,i).trim());start=i+1;}}
 cells.push(line.slice(start).trim());if(/^\s*\|/.test(line))cells.shift();if(lastPipe>=0&&!line.slice(lastPipe+1).trim())cells.pop();return cells;
}
export function markdownTables(source:string):MarkdownTable[]{
 if(source.length>65536)return [];const lines=source.split('\n'),starts=[0];for(let i=0;i<lines.length;i++)starts.push(starts[i]+lines[i].length+1);
 return structureParser.parse(source,{}).filter(token=>token.type==='table_open'&&token.level===0&&token.map).flatMap(token=>{
  const [first,last]=token.map!,raw=lines.slice(first,last),header=tableCells(raw[0]);if(header.length>32||raw.length>258)return [];
  const align=tableCells(raw[1]).map(cell=>cell.startsWith(':')?(cell.endsWith(':')?'center':'left'):cell.endsWith(':')?'right':'none') as MarkdownTable['align'];
  return [{from:starts[first],to:Math.min(source.length,starts[last]-1),rows:[header,...raw.slice(2).map(line=>tableCells(line))].map(row=>Array.from({length:header.length},(_,i)=>row[i]??'')),align}];
 });
}
export type TableAction='row-before'|'row-after'|'row-delete'|'column-before'|'column-after'|'column-delete'|'left'|'center'|'right'|'none';
export function tableMarkdown(table:MarkdownTable){return [table.rows[0],table.align.map(align=>align==='center'?':---:':align==='left'?':---':align==='right'?'---:':'---'),...table.rows.slice(1)].map(row=>'| '+row.join(' | ')+' |').join('\n');}
export function editTable(from:number,row:number,column:number,action:TableAction|string,value?:string):StateCommand{return ({state,dispatch})=>{
 if(state.readOnly)return false;const table=markdownTables(state.doc.toString()).find(table=>table.from===from);if(!table||!table.rows[row]||column<0||column>=table.align.length)return false;
 if(action==='cell'){if(value===undefined||/[\r\n]/.test(value))return false;table.rows[row][column]=value.replace(/(\\*)\|/g,(match,slashes:string)=>slashes.length%2?match:slashes+'\\|');}
 else if(action==='row-before'||action==='row-after'){if(table.rows.length>=257)return false;table.rows.splice(Math.max(1,row+(action==='row-after'?1:0)),0,table.align.map(()=>''));}
 else if(action==='row-delete'){if(row===0||table.rows.length<=2)return false;table.rows.splice(row,1);}
 else if(action==='column-before'||action==='column-after'){if(table.align.length>=32)return false;const at=column+(action==='column-after'?1:0);table.align.splice(at,0,'none');for(const cells of table.rows)cells.splice(at,0,'');}
 else if(action==='column-delete'){if(table.align.length<=1)return false;table.align.splice(column,1);for(const cells of table.rows)cells.splice(column,1);}
 else if(['left','center','right','none'].includes(action))table.align[column]=action as MarkdownTable['align'][number];else return false;
 const insert=tableMarkdown(table);if(insert===state.sliceDoc(table.from,table.to))return true;dispatch(state.update({changes:{from:table.from,to:table.to,insert},selection:EditorSelection.single(table.from),annotations:isolateHistory.of('full'),userEvent:'input.table'}));return true;
};}
