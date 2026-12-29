export interface Geometry {x:number;y:number;width:number;height:number}
export interface PanelLayout extends Geometry {locked:boolean;viewConfigJson:string}
export type ResizeDirection='left'|'right'|'top'|'bottom'|'topLeft'|'topRight'|'bottomLeft'|'bottomRight';
export interface LayoutUpdate {layout:PanelLayout;verticalGuide?:number;horizontalGuide?:number}
export const resizeDirections:ResizeDirection[]=['left','right','top','bottom','topLeft','topRight','bottomLeft','bottomRight'];
export const geometry=({x,y,width,height}:Geometry):Geometry=>({x,y,width,height});
export const sameGeometry=(a:Geometry,b:Geometry)=>a.x===b.x&&a.y===b.y&&a.width===b.width&&a.height===b.height;

export type Size=Pick<Geometry,'width'|'height'>;
interface Limits {minWidth?:number;minHeight?:number}
interface Placement {panelId:string;geometry:Geometry&{locked?:boolean};view?:Limits}
interface CanvasRow extends Placement {geometry:PanelLayout}
const panelFloor=40;
const epsilon=1e-9;
const minimumAxis=(value?:number)=>value!==undefined&&Number.isFinite(value)&&value>panelFloor?value:panelFloor;
export function panelMinimum(view?:Limits):Size{
 return {width:minimumAxis(view?.minWidth),height:minimumAxis(view?.minHeight)};
}
export function normalizedMinimum(area:Size,view?:Limits):Size{
 const minimum=panelMinimum(view);
 return {width:area.width>0?Math.min(1,minimum.width/area.width):1,height:area.height>0?Math.min(1,minimum.height/area.height):1};
}
export function canvasMinimum(panels:readonly Placement[]):Size{
 let width=0,height=0;
 for(const panel of panels){
  const minimum=panelMinimum(panel.view);
  width=Math.max(width,minimum.width/panel.geometry.width);
  height=Math.max(height,minimum.height/panel.geometry.height);
 }
 return {width:Math.ceil(width-epsilon),height:Math.ceil(height-epsilon)};
}
export function readingOrder<T extends Placement>(panels:readonly T[],height:number){
 const topFirst=panels.slice().sort((a,b)=>a.geometry.y-b.geometry.y||a.geometry.x-b.geometry.x);
 const tolerance=Math.min(.04,16/height),ordered:T[]=[];
 for(let first=0;first<topFirst.length;){
  let last=first+1;
  while(last<topFirst.length&&topFirst[last].geometry.y-topFirst[first].geometry.y<=tolerance)last++;
  ordered.push(...topFirst.slice(first,last).sort((a,b)=>a.geometry.x-b.geometry.x||a.panelId.localeCompare(b.panelId)));
  first=last;
 }
 return ordered;
}
function tracks(minima:number[],extent:number){
 const total=minima.reduce((sum,value)=>sum+value,0);
 if(total>extent+epsilon)return;
 const equal=minima.every(value=>value*minima.length<=extent+epsilon);
 const surplus=(extent-total)/minima.length;
 let edge=0;
 return minima.map((value,index)=>{
  const start=edge;
  edge=index===minima.length-1?1:edge+(equal?1/minima.length:(value+surplus)/extent);
  return {start,length:edge-start};
 });
}
export function tilePanels(panels:readonly Placement[],{width,height}:Size):Placement[]|null {
 if(!panels.length||panels.some(panel=>panel.geometry.locked)||!(width>=panelFloor&&height>=panelFloor))return null;
 const count=panels.length,ordered=readingOrder(panels,height);
 const first=Math.ceil(count/Math.floor(width/panelFloor)),last=Math.min(count,Math.floor(height/panelFloor));
 const preferred=Math.ceil(count/Math.ceil(Math.sqrt(count)));
 const counts=Array.from({length:Math.max(0,last-first+1)},(_,index)=>first+index);
 for(const rows of counts.sort((a,b)=>Math.abs(a-preferred)-Math.abs(b-preferred))){
  let offset=0;
  const grid=Array.from({length:rows},(_,row)=>{
   const start=offset;
   offset+=Math.floor(count/rows)+(row<count%rows?1:0);
   return ordered.slice(start,offset);
  });
  const heights=tracks(grid.map(line=>Math.max(...line.map(panel=>panelMinimum(panel.view).height))),height);
  if(!heights)continue;
  const result:Placement[]=[];
  for(const [row,line] of grid.entries()){
   const widths=tracks(line.map(panel=>panelMinimum(panel.view).width),width);
   if(!widths)break;
   for(const [column,panel] of line.entries()){
    result.push({panelId:panel.panelId,geometry:{x:widths[column].start,y:heights[row].start,width:widths[column].length,height:heights[row].length}});
   }
  }
  if(result.length===count)return result;
 }
 return null;
}
const threshold=.008;
export function overlaps(a:Geometry,b:Geometry){
 return a.x+epsilon<b.x+b.width&&b.x+epsilon<a.x+a.width&&a.y+epsilon<b.y+b.height&&b.y+epsilon<a.y+a.height;
}
function vacancy(box:PanelLayout,others:readonly Geometry[]){
 if(!others.some(row=>overlaps(box,row)))return box;
 const xs=new Set([box.x,0,1-box.width]);
 for(const other of others)xs.add(other.x-box.width).add(other.x+other.width);
 const topFirst=others.slice().sort((a,b)=>a.y-b.y);
 let best:PanelLayout|undefined,distance=Infinity;
 for(const edge of xs){
  if(edge < -epsilon||edge+box.width>1+epsilon)continue;
  const x=clamp(edge,0,1-box.width),dx=(x-box.x)**2;
  if(dx>=distance)continue;
  let top=0;
  const consider=(bottom:number)=>{
   if(bottom-top+epsilon<box.height)return;
   const y=clamp(box.y,Math.min(top,1-box.height),bottom-box.height);
   const cost=dx+(y-box.y)**2;
   if(cost<distance){best={...box,x,y};distance=cost;}
  };
  for(const other of topFirst){
   if(x+epsilon>=other.x+other.width||other.x+epsilon>=x+box.width)continue;
   consider(other.y);
   top=Math.max(top,other.y+other.height);
  }
  consider(1);
 }
 return best;
}
export function placePanel(box:PanelLayout,others:readonly Geometry[],area:Size,view?:Limits):PanelLayout|undefined{
 const minimum=panelMinimum(view);
 if(!(area.width>=minimum.width&&area.height>=minimum.height))return;
 const limit=normalizedMinimum(area,view);
 const preferred=normalized(box,limit);
 const exact=vacancy(preferred,others);
 if(exact)return exact;
 const slot=vacancy({...preferred,...limit},others);
 if(!slot)return;
 let left=0,top=0,right=1,bottom=1;
 for(const other of others){
  if(slot.y+epsilon>=other.y+other.height||other.y+epsilon>=slot.y+slot.height)continue;
  if(other.x<slot.x)left=Math.max(left,other.x+other.width);
  else right=Math.min(right,other.x);
 }
 const width=clamp(preferred.width,limit.width,right-left);
 const x=clamp(preferred.x,left,right-width);
 for(const other of others){
  if(x+epsilon>=other.x+other.width||other.x+epsilon>=x+width)continue;
  if(other.y<slot.y)top=Math.max(top,other.y+other.height);
  else bottom=Math.min(bottom,other.y);
 }
 const height=clamp(preferred.height,limit.height,bottom-top);
 return normalized({...box,x,y:clamp(preferred.y,top,bottom-height),width,height},limit);
}
function arrange(rows:readonly CanvasRow[],area?:Size){
 const boxes=rows.map<PanelLayout|undefined>(()=>undefined),occupied:PanelLayout[]=[];
 for(const locked of [true,false])for(const [index,row] of rows.entries()){
  const box=row.geometry;
  if(box.locked!==locked)continue;
  const minimum=panelMinimum(row.view);
  if(area&&(box.width*area.width+epsilon<minimum.width||box.height*area.height+epsilon<minimum.height))continue;
  if(occupied.some(other=>overlaps(box,other)))continue;
  boxes[index]=box;
  occupied.push(box);
 }
 for(const [index,row] of rows.entries()){
  if(boxes[index]||row.geometry.locked)continue;
  const box=area?placePanel(row.geometry,occupied,area,row.view):vacancy(row.geometry,occupied);
  if(box){
   boxes[index]=box;
   occupied.push(box);
  }
 }
 if(boxes.every(Boolean)||rows.some(row=>row.geometry.locked))return boxes;
 const side=Math.ceil(Math.sqrt(rows.length));
 const extent=area??{
  width:side*Math.max(...rows.map(row=>panelMinimum(row.view).width)),
  height:side*Math.max(...rows.map(row=>panelMinimum(row.view).height))
 };
 const capacity=Math.floor(extent.width/panelFloor)*Math.floor(extent.height/panelFloor);
 if(capacity<=occupied.length)return boxes;
 const visible=rows.filter((_,index)=>boxes[index]);
 const missing=rows.filter((row,index)=>{
  const minimum=panelMinimum(row.view);
  return !boxes[index]&&minimum.width<=extent.width&&minimum.height<=extent.height;
 });
 const candidates=visible.concat(readingOrder(missing,extent.height).slice(0,capacity-visible.length));
 if(candidates.length===visible.length)return boxes;
 const tiled=tilePanels(candidates,extent);
 if(!tiled)return boxes;
 const cells=new Map(tiled.map(cell=>[cell.panelId,cell.geometry]));
 return rows.map(row=>{
  const cell=cells.get(row.panelId);
  return cell?{...row.geometry,...cell}:undefined;
 });
}
export function solveCanvas(rows:readonly CanvasRow[],area:Size){
 const boxes=arrange(rows);
 const resolved=rows.map((row,index)=>({...row,geometry:boxes[index]??row.geometry}));
 const minimum=canvasMinimum(resolved);
 const constrained=area.width<minimum.width||area.height<minimum.height||boxes.some(box=>!box);
 return {boxes:constrained?arrange(resolved,area):boxes,minimum,constrained};
}
export function canvasPoint(point:{x:number;y:number},area:{pagePosition:{x:number;y:number};bounds:{size:{width:number;height:number}}}){
 const {width,height}=area.bounds.size;
 const x=(point.x-area.pagePosition.x)/width,y=(point.y-area.pagePosition.y)/height;
 if(width>0&&height>0&&x>=0&&y>=0&&x<=1&&y<=1)return {x,y};
}
export function moveLayout(layout:PanelLayout,dx:number,dy:number,siblings:Geometry[]=[],snap=true):LayoutUpdate {
 if(layout.locked)return {layout};
 const proposal=proposedMove(layout,dx,dy,siblings,snap);
 const legal=vacancy(proposal.layout,siblings)??layout;
 if(legal===proposal.layout)return proposal;
 return {layout:legal,verticalGuide:legal.x===proposal.layout.x?proposal.verticalGuide:legal.x+(dx>0?legal.width:0),
  horizontalGuide:legal.y===proposal.layout.y?proposal.horizontalGuide:legal.y+(dy>0?legal.height:0)};
}
export function resizeLayout(layout:PanelLayout,direction:ResizeDirection,dx:number,dy:number,siblings:Geometry[],snap:boolean,preserveAspect:boolean,limit:Size):LayoutUpdate {
 if(layout.locked)return {layout};
 const proposal=proposedResize(layout,direction,dx,dy,siblings,snap,preserveAspect,limit);
 const next=proposal.layout;
 let stop=1,verticalGuide:number|undefined,horizontalGuide:number|undefined;
 for(const neighbor of siblings){
  if(!overlaps(next,neighbor))continue;
  const contacts=[
   {gap:neighbor.x-layout.x-layout.width,penetration:next.x+next.width-neighbor.x,x:neighbor.x},
   {gap:layout.x-neighbor.x-neighbor.width,penetration:neighbor.x+neighbor.width-next.x,x:neighbor.x+neighbor.width},
   {gap:neighbor.y-layout.y-layout.height,penetration:next.y+next.height-neighbor.y,y:neighbor.y},
   {gap:layout.y-neighbor.y-neighbor.height,penetration:neighbor.y+neighbor.height-next.y,y:neighbor.y+neighbor.height}
  ];
  let entry=-1,vertical:number|undefined,horizontal:number|undefined;
  for(const contact of contacts){
   if(contact.gap < -epsilon)continue;
   const gap=Math.max(0,contact.gap),time=gap/(gap+contact.penetration);
   if(time>entry){entry=time;vertical=contact.x;horizontal=contact.y;}
  }
  if(entry>=0&&entry<stop){stop=entry;verticalGuide=vertical;horizontalGuide=horizontal;}
 }
 if(stop===1)return proposal;
 const interpolate=(from:number,to:number)=>from+(to-from)*stop;
 return {layout:normalized({...layout,x:interpolate(layout.x,next.x),y:interpolate(layout.y,next.y),
  width:interpolate(layout.width,next.width),height:interpolate(layout.height,next.height)},limit),verticalGuide,horizontalGuide};
}
const clamp=(value:number,min:number,max:number)=>Math.max(min,Math.min(max,value));
const leftEdge=(direction:ResizeDirection)=>direction==='left'||direction==='topLeft'||direction==='bottomLeft';
const rightEdge=(direction:ResizeDirection)=>direction==='right'||direction==='topRight'||direction==='bottomRight';
const topEdge=(direction:ResizeDirection)=>direction==='top'||direction==='topLeft'||direction==='topRight';
const bottomEdge=(direction:ResizeDirection)=>direction==='bottom'||direction==='bottomLeft'||direction==='bottomRight';
function normalized(layout:PanelLayout,limit?:Size):PanelLayout {
 const width=clamp(layout.width,limit?.width??0,1),height=clamp(layout.height,limit?.height??0,1);
 return {...layout,width,height,x:clamp(layout.x,0,1-width),y:clamp(layout.y,0,1-height)};
}
function moveSnap(position:number,size:number,siblings:[number,number][]):{position:number;guide:number}|undefined {
 const candidates=[{position:0,guide:0},{position:1-size,guide:1}];
 for(const [start,length] of siblings)candidates.push({position:start,guide:start},{position:start+length-size,guide:start+length},{position:start+length,guide:start+length},{position:start-size,guide:start});
 let nearest=candidates[0];for(const candidate of candidates)if(Math.abs(candidate.position-position)<Math.abs(nearest.position-position))nearest=candidate;
 return Math.abs(nearest.position-position)<=threshold?nearest:undefined;
}
function edgeSnap(edge:number,candidates:number[],min:number,max:number):number|undefined {
 let nearest:number|undefined;for(const candidate of candidates)if(candidate>=min&&candidate<=max&&(nearest===undefined||Math.abs(candidate-edge)<Math.abs(nearest-edge)))nearest=candidate;
 return nearest!==undefined&&Math.abs(nearest-edge)<=threshold?nearest:undefined;
}
const horizontalCandidates=(direction:ResizeDirection,siblings:Geometry[])=>[leftEdge(direction)?0:1,...siblings.flatMap(sibling=>[sibling.x,sibling.x+sibling.width])];
const verticalCandidates=(direction:ResizeDirection,siblings:Geometry[])=>[topEdge(direction)?0:1,...siblings.flatMap(sibling=>[sibling.y,sibling.y+sibling.height])];
function fromEdges(layout:PanelLayout,direction:ResizeDirection,limit:Size,left:number,top:number,right:number,bottom:number):PanelLayout {
 if(leftEdge(direction))left=clamp(left,0,right-limit.width);if(rightEdge(direction))right=clamp(right,left+limit.width,1);
 if(topEdge(direction))top=clamp(top,0,bottom-limit.height);if(bottomEdge(direction))bottom=clamp(bottom,top+limit.height,1);
 return normalized({...layout,x:left,y:top,width:right-left,height:bottom-top},limit);
}
function cornerEdges(layout:PanelLayout,direction:ResizeDirection,scale:number):[number,number,number,number]{
 const right=layout.x+layout.width,bottom=layout.y+layout.height,width=layout.width*scale,height=layout.height*scale;
 return [leftEdge(direction)?right-width:layout.x,topEdge(direction)?bottom-height:layout.y,leftEdge(direction)?right:layout.x+width,topEdge(direction)?bottom:layout.y+height];
}
function proposedMove(layout:PanelLayout,deltaX:number,deltaY:number,siblings:Geometry[]=[],snap=true):LayoutUpdate {
 let next=normalized({...layout,x:layout.x+deltaX,y:layout.y+deltaY});if(!snap)return {layout:next};
 const horizontal=moveSnap(next.x,next.width,siblings.map(sibling=>[sibling.x,sibling.width])),vertical=moveSnap(next.y,next.height,siblings.map(sibling=>[sibling.y,sibling.height]));
 next=normalized({...next,x:horizontal?.position??next.x,y:vertical?.position??next.y});return {layout:next,verticalGuide:horizontal?.guide,horizontalGuide:vertical?.guide};
}
function proposedResize(layout:PanelLayout,direction:ResizeDirection,deltaX:number,deltaY:number,siblings:Geometry[],snap:boolean,preserveAspect:boolean,limit:Size):LayoutUpdate {
 if(preserveAspect)return resizeAspect(layout,direction,deltaX,deltaY,siblings,snap,limit);
 let left=layout.x,top=layout.y,right=left+layout.width,bottom=top+layout.height,verticalGuide:number|undefined,horizontalGuide:number|undefined;
 if(leftEdge(direction))left+=deltaX;if(rightEdge(direction))right+=deltaX;if(topEdge(direction))top+=deltaY;if(bottomEdge(direction))bottom+=deltaY;
 if(snap){
  if(leftEdge(direction)||rightEdge(direction)){const value=edgeSnap(leftEdge(direction)?left:right,horizontalCandidates(direction,siblings),leftEdge(direction)?0:left+limit.width,leftEdge(direction)?right-limit.width:1);if(value!==undefined){if(leftEdge(direction))left=value;else right=value;verticalGuide=value;}}
  if(topEdge(direction)||bottomEdge(direction)){const value=edgeSnap(topEdge(direction)?top:bottom,verticalCandidates(direction,siblings),topEdge(direction)?0:top+limit.height,topEdge(direction)?bottom-limit.height:1);if(value!==undefined){if(topEdge(direction))top=value;else bottom=value;horizontalGuide=value;}}
 }
 return {layout:fromEdges(layout,direction,limit,left,top,right,bottom),verticalGuide,horizontalGuide};
}
function resizeAspect(layout:PanelLayout,direction:ResizeDirection,deltaX:number,deltaY:number,siblings:Geometry[],snap:boolean,limit:Size):LayoutUpdate {
 const left=layout.x,top=layout.y,right=left+layout.width,bottom=top+layout.height,ratio=layout.width/layout.height,minScale=Math.max(limit.width/layout.width,limit.height/layout.height);
 const horizontal=leftEdge(direction)||rightEdge(direction),vertical=topEdge(direction)||bottomEdge(direction);
 if(horizontal&&!vertical){
  const center=(top+bottom)/2,maxHeight=2*Math.min(center,1-center),fixed=leftEdge(direction),maxScale=Math.min(ratio*maxHeight/layout.width,(fixed?right:1-left)/layout.width);
  let scale=clamp((layout.width+(fixed?-deltaX:deltaX))/layout.width,minScale,maxScale),verticalGuide:number|undefined;
  if(snap){const value=edgeSnap(fixed?left+deltaX:right+deltaX,horizontalCandidates(direction,siblings),fixed?0:left+limit.width,fixed?right-limit.width:1);if(value!==undefined){const proposed=(fixed?right-value:value-left)/layout.width;if(proposed>=minScale&&proposed<=maxScale){scale=proposed;verticalGuide=value;}}}
  const width=layout.width*scale,height=layout.height*scale;return {layout:fromEdges(layout,direction,limit,fixed?right-width:left,center-height/2,fixed?right:left+width,center+height/2),verticalGuide};
 }
 if(vertical&&!horizontal){
  const center=(left+right)/2,maxWidth=2*Math.min(center,1-center),fixed=topEdge(direction),maxScale=Math.min(maxWidth/ratio/layout.height,(fixed?bottom:1-top)/layout.height);
  let scale=clamp((layout.height+(fixed?-deltaY:deltaY))/layout.height,minScale,maxScale),horizontalGuide:number|undefined;
  if(snap){const value=edgeSnap(fixed?top+deltaY:bottom+deltaY,verticalCandidates(direction,siblings),fixed?0:top+limit.height,fixed?bottom-limit.height:1);if(value!==undefined){const proposed=(fixed?bottom-value:value-top)/layout.height;if(proposed>=minScale&&proposed<=maxScale){scale=proposed;horizontalGuide=value;}}}
  const width=layout.width*scale,height=layout.height*scale;return {layout:fromEdges(layout,direction,limit,center-width/2,fixed?bottom-height:top,center+width/2,fixed?bottom:top+height),horizontalGuide};
 }
 const relativeWidth=(layout.width+(leftEdge(direction)?-deltaX:deltaX))/layout.width,relativeHeight=(layout.height+(topEdge(direction)?-deltaY:deltaY))/layout.height;
 const maxScale=Math.min((leftEdge(direction)?right:1-left)/layout.width,(topEdge(direction)?bottom:1-top)/layout.height);
 let scale=clamp(Math.abs(relativeWidth-1)>=Math.abs(relativeHeight-1)?relativeWidth:relativeHeight,minScale,maxScale);
 const proposed=cornerEdges(layout,direction,scale),candidates:{edge:number;scale:number;correction:number;horizontal:boolean}[]=[];
 if(snap){
  const x=leftEdge(direction)?proposed[0]:proposed[2],y=topEdge(direction)?proposed[1]:proposed[3];
  const snappedX=edgeSnap(x,horizontalCandidates(direction,siblings),leftEdge(direction)?0:left+limit.width,leftEdge(direction)?right-limit.width:1),snappedY=edgeSnap(y,verticalCandidates(direction,siblings),topEdge(direction)?0:top+limit.height,topEdge(direction)?bottom-limit.height:1);
  if(snappedX!==undefined){const next=(leftEdge(direction)?right-snappedX:snappedX-left)/layout.width;if(next>=minScale&&next<=maxScale)candidates.push({edge:snappedX,scale:next,correction:Math.abs(snappedX-x),horizontal:true});}
  if(snappedY!==undefined){const next=(topEdge(direction)?bottom-snappedY:snappedY-top)/layout.height;if(next>=minScale&&next<=maxScale)candidates.push({edge:snappedY,scale:next,correction:Math.abs(snappedY-y),horizontal:false});}
 }
 candidates.sort((a,b)=>a.correction-b.correction);const selected=candidates[0];if(selected)scale=selected.scale;
 return {layout:fromEdges(layout,direction,limit,...cornerEdges(layout,direction,scale)),verticalGuide:selected?.horizontal?selected.edge:undefined,horizontalGuide:selected&&!selected.horizontal?selected.edge:undefined};
}
