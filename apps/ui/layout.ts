export interface Geometry {x:number;y:number;width:number;height:number}
export interface PanelLayout extends Geometry {locked:boolean;viewConfigJson:string}
export type ResizeDirection='left'|'right'|'top'|'bottom'|'topLeft'|'topRight'|'bottomLeft'|'bottomRight';
export interface LayoutUpdate {layout:PanelLayout;verticalGuide?:number;horizontalGuide?:number}
export const resizeDirections:ResizeDirection[]=['left','right','top','bottom','topLeft','topRight','bottomLeft','bottomRight'];
export const minimum=.12;
export const geometry=({x,y,width,height}:Geometry):Geometry=>({x,y,width,height});
export const sameGeometry=(a:Geometry,b:Geometry)=>a.x===b.x&&a.y===b.y&&a.width===b.width&&a.height===b.height;

interface Placement {panelId:string;geometry:Geometry}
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
export function tilePanels(panels:readonly Placement[],{width,height}:Pick<Geometry,'width'|'height'>):Placement[]|null {
 if(!panels.length||width<=0||height<=0)return null;
 const count=panels.length,axisLimit=Math.floor(1/minimum);
 const maxColumns=Math.min(axisLimit,Math.max(1,Math.floor(width/280)));
 const maxRows=Math.min(axisLimit,Math.max(1,Math.floor(height/144)));
 const columns=Math.min(maxColumns,Math.max(Math.ceil(Math.sqrt(count)),Math.ceil(count/maxRows)));
 const rows=Math.ceil(count/columns);
 if(rows>maxRows)return null;
 const ordered=readingOrder(panels,height);
 const result:Placement[]=[];
 for(let row=0;row<rows;row++){
  const cells=Math.floor(count/rows)+(row<count%rows?1:0);
  const y=row/rows,bottom=(row+1)/rows;
  for(let column=0;column<cells;column++){
   const x=column/cells,right=(column+1)/cells;
   result.push({panelId:ordered[result.length].panelId,geometry:{x,y,width:right-x,height:bottom-y}});
  }
 }
 return result;
}
const threshold=.008;
const epsilon=1e-9;
export function overlaps(a:Geometry,b:Geometry){
 return a.x+epsilon<b.x+b.width&&b.x+epsilon<a.x+a.width&&a.y+epsilon<b.y+b.height&&b.y+epsilon<a.y+a.height;
}
export function vacancy(box:PanelLayout,others:Geometry[]){
 const clear=(candidate:Geometry)=>!others.some(row=>overlaps(candidate,row));
 if(clear(box))return box;
 const xs=new Set([box.x,0,1-box.width]),ys=new Set([box.y,0,1-box.height]);
 for(const other of others){
  xs.add(other.x-box.width).add(other.x+other.width);
  ys.add(other.y-box.height).add(other.y+other.height);
 }
 let best:PanelLayout|undefined,distance=Infinity;
 for(const x of xs)for(const y of ys){
  if(x<0||y<0||x+box.width>1||y+box.height>1)continue;
  const cost=(x-box.x)**2+(y-box.y)**2;
  if(cost>=distance)continue;
  const candidate={...box,x,y};
  if(clear(candidate)){best=candidate;distance=cost;}
 }
 return best;
}
export function arrange(boxes:PanelLayout[],adding=false){
 const result:PanelLayout[]=[],occupied:PanelLayout[]=[];
 for(const locked of [true,false])for(const [index,box] of boxes.entries()){
  if(box.locked!==locked)continue;
  const found=vacancy(box,occupied);
  if(!found){
   if(adding&&boxes.some(row=>row.locked))return;
   const grid=tilePanels(boxes.map((geometry,index)=>({panelId:String(index),geometry})),{width:2240,height:1440});
   if(!grid)return;
   for(const cell of grid)result[+cell.panelId]={...boxes[+cell.panelId],...cell.geometry};
   return result;
  }
  result[index]=found;
  occupied.push(found);
 }
 return result;
}
export function canvasPoint(point:{x:number;y:number},area:{pagePosition:{x:number;y:number};bounds:{size:{width:number;height:number}}}){
 const {width,height}=area.bounds.size;
 const x=(point.x-area.pagePosition.x)/width,y=(point.y-area.pagePosition.y)/height;
 if(width>0&&height>0&&x>=0&&y>=0&&x<=1&&y<=1)return {x,y};
}
export function moveLayout(layout:PanelLayout,dx:number,dy:number,siblings:Geometry[]=[],snap=true):LayoutUpdate {
 const proposal=proposedMove(layout,dx,dy,siblings,snap);
 const legal=vacancy(proposal.layout,siblings)??layout;
 if(legal===proposal.layout)return proposal;
 return {layout:legal,verticalGuide:legal.x===proposal.layout.x?proposal.verticalGuide:legal.x+(dx>0?legal.width:0),
  horizontalGuide:legal.y===proposal.layout.y?proposal.horizontalGuide:legal.y+(dy>0?legal.height:0)};
}
export function resizeLayout(layout:PanelLayout,direction:ResizeDirection,dx:number,dy:number,siblings:Geometry[]=[],snap=true,preserveAspect=false):LayoutUpdate {
 const proposal=proposedResize(layout,direction,dx,dy,siblings,snap,preserveAspect);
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
  width:interpolate(layout.width,next.width),height:interpolate(layout.height,next.height)}),verticalGuide,horizontalGuide};
}
const clamp=(value:number,min:number,max:number)=>Math.max(min,Math.min(max,value));
const leftEdge=(direction:ResizeDirection)=>direction==='left'||direction==='topLeft'||direction==='bottomLeft';
const rightEdge=(direction:ResizeDirection)=>direction==='right'||direction==='topRight'||direction==='bottomRight';
const topEdge=(direction:ResizeDirection)=>direction==='top'||direction==='topLeft'||direction==='topRight';
const bottomEdge=(direction:ResizeDirection)=>direction==='bottom'||direction==='bottomLeft'||direction==='bottomRight';
function normalized(layout:PanelLayout):PanelLayout {const width=clamp(layout.width,minimum,1),height=clamp(layout.height,minimum,1);return {...layout,width,height,x:clamp(layout.x,0,1-width),y:clamp(layout.y,0,1-height)};}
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
function fromEdges(layout:PanelLayout,direction:ResizeDirection,left:number,top:number,right:number,bottom:number):PanelLayout {
 if(leftEdge(direction))left=clamp(left,0,right-minimum);if(rightEdge(direction))right=clamp(right,left+minimum,1);
 if(topEdge(direction))top=clamp(top,0,bottom-minimum);if(bottomEdge(direction))bottom=clamp(bottom,top+minimum,1);
 return normalized({...layout,x:left,y:top,width:right-left,height:bottom-top});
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
function proposedResize(layout:PanelLayout,direction:ResizeDirection,deltaX:number,deltaY:number,siblings:Geometry[]=[],snap=true,preserveAspect=false):LayoutUpdate {
 if(preserveAspect)return resizeAspect(layout,direction,deltaX,deltaY,siblings,snap);
 let left=layout.x,top=layout.y,right=left+layout.width,bottom=top+layout.height,verticalGuide:number|undefined,horizontalGuide:number|undefined;
 if(leftEdge(direction))left+=deltaX;if(rightEdge(direction))right+=deltaX;if(topEdge(direction))top+=deltaY;if(bottomEdge(direction))bottom+=deltaY;
 if(snap){
  if(leftEdge(direction)||rightEdge(direction)){const value=edgeSnap(leftEdge(direction)?left:right,horizontalCandidates(direction,siblings),leftEdge(direction)?0:left+minimum,leftEdge(direction)?right-minimum:1);if(value!==undefined){if(leftEdge(direction))left=value;else right=value;verticalGuide=value;}}
  if(topEdge(direction)||bottomEdge(direction)){const value=edgeSnap(topEdge(direction)?top:bottom,verticalCandidates(direction,siblings),topEdge(direction)?0:top+minimum,topEdge(direction)?bottom-minimum:1);if(value!==undefined){if(topEdge(direction))top=value;else bottom=value;horizontalGuide=value;}}
 }
 return {layout:fromEdges(layout,direction,left,top,right,bottom),verticalGuide,horizontalGuide};
}
function resizeAspect(layout:PanelLayout,direction:ResizeDirection,deltaX:number,deltaY:number,siblings:Geometry[],snap:boolean):LayoutUpdate {
 const left=layout.x,top=layout.y,right=left+layout.width,bottom=top+layout.height,ratio=layout.width/layout.height,minScale=Math.max(minimum/layout.width,minimum/layout.height);
 const horizontal=leftEdge(direction)||rightEdge(direction),vertical=topEdge(direction)||bottomEdge(direction);
 if(horizontal&&!vertical){
  const center=(top+bottom)/2,maxHeight=2*Math.min(center,1-center),fixed=leftEdge(direction),maxScale=Math.min(ratio*maxHeight/layout.width,(fixed?right:1-left)/layout.width);
  let scale=clamp((layout.width+(fixed?-deltaX:deltaX))/layout.width,minScale,maxScale),verticalGuide:number|undefined;
  if(snap){const value=edgeSnap(fixed?left+deltaX:right+deltaX,horizontalCandidates(direction,siblings),fixed?0:left+minimum,fixed?right-minimum:1);if(value!==undefined){const proposed=(fixed?right-value:value-left)/layout.width;if(proposed>=minScale&&proposed<=maxScale){scale=proposed;verticalGuide=value;}}}
  const width=layout.width*scale,height=layout.height*scale;return {layout:fromEdges(layout,direction,fixed?right-width:left,center-height/2,fixed?right:left+width,center+height/2),verticalGuide};
 }
 if(vertical&&!horizontal){
  const center=(left+right)/2,maxWidth=2*Math.min(center,1-center),fixed=topEdge(direction),maxScale=Math.min(maxWidth/ratio/layout.height,(fixed?bottom:1-top)/layout.height);
  let scale=clamp((layout.height+(fixed?-deltaY:deltaY))/layout.height,minScale,maxScale),horizontalGuide:number|undefined;
  if(snap){const value=edgeSnap(fixed?top+deltaY:bottom+deltaY,verticalCandidates(direction,siblings),fixed?0:top+minimum,fixed?bottom-minimum:1);if(value!==undefined){const proposed=(fixed?bottom-value:value-top)/layout.height;if(proposed>=minScale&&proposed<=maxScale){scale=proposed;horizontalGuide=value;}}}
  const width=layout.width*scale,height=layout.height*scale;return {layout:fromEdges(layout,direction,center-width/2,fixed?bottom-height:top,center+width/2,fixed?bottom:top+height),horizontalGuide};
 }
 const relativeWidth=(layout.width+(leftEdge(direction)?-deltaX:deltaX))/layout.width,relativeHeight=(layout.height+(topEdge(direction)?-deltaY:deltaY))/layout.height;
 const maxScale=Math.min((leftEdge(direction)?right:1-left)/layout.width,(topEdge(direction)?bottom:1-top)/layout.height);
 let scale=clamp(Math.abs(relativeWidth-1)>=Math.abs(relativeHeight-1)?relativeWidth:relativeHeight,minScale,maxScale);
 const proposed=cornerEdges(layout,direction,scale),candidates:{edge:number;scale:number;correction:number;horizontal:boolean}[]=[];
 if(snap){
  const x=leftEdge(direction)?proposed[0]:proposed[2],y=topEdge(direction)?proposed[1]:proposed[3];
  const snappedX=edgeSnap(x,horizontalCandidates(direction,siblings),leftEdge(direction)?0:left+minimum,leftEdge(direction)?right-minimum:1),snappedY=edgeSnap(y,verticalCandidates(direction,siblings),topEdge(direction)?0:top+minimum,topEdge(direction)?bottom-minimum:1);
  if(snappedX!==undefined){const next=(leftEdge(direction)?right-snappedX:snappedX-left)/layout.width;if(next>=minScale&&next<=maxScale)candidates.push({edge:snappedX,scale:next,correction:Math.abs(snappedX-x),horizontal:true});}
  if(snappedY!==undefined){const next=(topEdge(direction)?bottom-snappedY:snappedY-top)/layout.height;if(next>=minScale&&next<=maxScale)candidates.push({edge:snappedY,scale:next,correction:Math.abs(snappedY-y),horizontal:false});}
 }
 candidates.sort((a,b)=>a.correction-b.correction);const selected=candidates[0];if(selected)scale=selected.scale;
 return {layout:fromEdges(layout,direction,...cornerEdges(layout,direction,scale)),verticalGuide:selected?.horizontal?selected.edge:undefined,horizontalGuide:selected&&!selected.horizontal?selected.edge:undefined};
}
