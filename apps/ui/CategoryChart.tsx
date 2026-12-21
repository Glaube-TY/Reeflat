import {Canvas,signal,type CanvasRenderingContext2D} from "nsh";
import {appearanceTokens} from "./native-appearance";
import {axisFontSize,categoryStatistics,chartCategoryLabel,chartLayout,chartNumber,tooltipBox,trendStatistics,type Currency} from "./summary-statistics";

type Props={label:string;currency:Currency;testID?:string}&(
 {categories:ReadonlyMap<string,bigint>}|{
 days:ReadonlyMap<string,{income:bigint;expense:bigint}>;month:string;income:string;expense:string;
 });
const font=axisFontSize+"px sans-serif";
function line(context:CanvasRenderingContext2D,x:number,y:number,endX:number,endY:number){
 context.beginPath();context.moveTo(x,y);context.lineTo(endX,endY);context.stroke();
}
export function chartColors(palette=appearanceTokens()){
 return {axis:palette["text-muted"],grid:palette.border,guide:palette["border-strong"],text:palette.text,
  background:palette["color-scheme"]==="dark"?palette["surface-soft"]:palette["popover-bg"],outline:palette["popover-border"]};
}
export function CategoryChart(props:Props){
 const hover=signal<{x:number;y:number}|null>(null);
 return <Canvas testID={props.testID} role="image" accessibilityLabel={props.label}
  style={{width:"100%",height:parseFloat(appearanceTokens().space)*40}}
  onMouseMove={event=>hover.set(event.position)} onMouseLeave={()=>hover.set(null)}
  onTouchStart={event=>hover.set({x:event.locationX,y:event.locationY})}
  onTouchMove={event=>hover.set({x:event.locationX,y:event.locationY})} onTouchCancel={()=>hover.set(null)}
  draw={(context,size)=>{
   context.font=font;
   const palette=appearanceTokens(),colors=chartColors(palette);
   const category="categories" in props;
   const rows=category?categoryStatistics(props.categories,props.currency):trendStatistics(props.month,props.days,props.currency);
   const labels=rows.map(row=>row.label),series=category?[rows.map(row=>"value" in row?row.value:0)]:[
    rows.map(row=>"income" in row?Number(row.income):0),rows.map(row=>"expense" in row?Number(row.expense):0)];
   const measure=(text:string)=>context.measureText(text).width;
   const drawing=chartLayout({...size,categories:category,labels,series,measure});
   const {left,right,top,bottom,band,zero,valueTicks,categoryTicks,bars}=drawing;
   context.lineWidth=1;
   context.strokeStyle=colors.grid;
   if(!category)for(const tick of valueTicks)line(context,left,tick.position,right,tick.position);
   context.save();context.beginPath();context.rect(left,top,right-left,bottom-top);context.clip();
   bars.forEach((rectangles,index)=>{context.fillStyle=index===0?palette.accent:palette.danger;
    for(const box of rectangles)context.fillRect(box.x+Math.min(0,box.width),box.y+Math.min(0,box.height),Math.abs(box.width),Math.abs(box.height));
   });
   context.restore();
   context.fillStyle=palette["text-secondary"];
   context.textAlign="right";context.textBaseline="middle";
   if(category){for(const tick of categoryTicks)context.fillText(chartCategoryLabel(tick.label,measure),left-8,tick.position);}
   else{
    context.strokeStyle=colors.axis;
    line(context,left,zero,right,zero);
    for(const tick of valueTicks)context.fillText(tick.label,left-8,tick.position);
    context.textAlign="center";context.textBaseline="top";
    for(const tick of categoryTicks){
     const boundary=tick.position-band/2;
     line(context,boundary,zero,boundary,zero+5);
     context.fillText(tick.label,tick.position,bottom+8);
    }
    if(categoryTicks.length)line(context,right,zero,right,zero+5);
   }
   const point=hover();
   if(!point||point.x<left||point.x>=right||point.y<top||point.y>=bottom||!band)return;
   const index=Math.min(labels.length-1,Math.floor((category?bottom-point.y:point.x-left)/band));
   if(index<0)return;
   const names=category?[]:"income" in props?[props.income,props.expense]:[];
   const lines=series.map((values,seriesIndex)=>[names[seriesIndex],chartNumber(values[index])].filter(Boolean).join("  "));
   context.strokeStyle=colors.guide;
   const coordinate=category?bottom-(index+.5)*band:left+(index+.5)*band;
   if(category)line(context,left,coordinate,right,coordinate);else line(context,coordinate,top,coordinate,bottom);
   const {x,y,width,height,texts}=tooltipBox(size,point,[labels[index],...lines],measure);
   context.fillStyle=colors.background;context.fillRect(x,y,width,height);
   context.strokeStyle=colors.outline;context.strokeRect(x,y,width,height);
   context.save();context.beginPath();context.rect(x,y,width,height);context.clip();
   context.fillStyle=colors.text;context.textAlign="left";context.textBaseline="top";
   texts.forEach((text,i)=>context.fillText(text,x+12,y+7+i*20));
   context.restore();
  }}/>;
}
