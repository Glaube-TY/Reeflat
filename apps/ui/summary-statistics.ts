export const currencyScale={CNY:2,USD:2,HKD:2,TWD:2,JPY:0,EUR:2,GBP:2,KRW:0,SGD:2,AUD:2,CAD:2} as const;
export type Currency=keyof typeof currencyScale;
export const axisFontSize=12;

export function chartNumber(value:number){
 const [integer,fraction]=String(value).split(".");
 return integer.replace(/\B(?=(\d{3})+(?!\d))/g,",")+(fraction===undefined?"":"."+fraction);
}
export function valueAxis(values:readonly number[]){
 const finite=values.filter(Number.isFinite);
 if(!finite.length)return {min:0,max:1,ticks:[]};
 const lower=Math.min(0,...finite),upper=Math.max(0,...finite)||(!lower?1:0);
 const ideal=(upper-lower)/5,power=Math.floor(Math.log10(ideal)),magnitude=10**power;
 const choices=[[1.5,1],[2.5,2],[4,3],[7,5],[Infinity,10]];
 const step=choices.find(([threshold])=>ideal/magnitude<threshold)![1]*magnitude;
 const minimum=Math.floor(Number((lower/step).toPrecision(12)));
 const maximum=Math.ceil(Number((upper/step).toPrecision(12)));
 const at=(index:number)=>Number((index*step).toPrecision(14));
 return {min:at(minimum),max:at(maximum),ticks:Array.from({length:maximum-minimum+1},(_,index)=>at(index+minimum))};
}
type Measure=(text:string)=>number;
export function chartCategoryLabel(label:string,measure:Measure,limit=100){
 if(measure(label)<=limit)return label;
 const characters=Array.from(label);
 do{characters.pop();}while(characters.length&&measure(characters.join("")+"...")>limit);
 return characters.join("")+"...";
}
export function tooltipBox(size:{width:number;height:number},point:{x:number;y:number},lines:string[],measure:Measure,bottom=size.height-4){
 const maxTipWidth=Math.max(48,size.width-8);
 const texts=lines.map(line=>chartCategoryLabel(line,measure,maxTipWidth-24));
 const width=Math.min(maxTipWidth,Math.max(...texts.map(measure))+24),height=texts.length*20+12;
 const left=point.x+12+width>size.width-4?point.x-width-12:point.x+12;
 const top=point.y+12+height>bottom?point.y-height-12:point.y+12;
 const clamp=(position:number,limit:number)=>Math.max(4,Math.min(position,limit-4));
 return {texts,width,height,x:clamp(left,size.width-width),y:clamp(top,bottom+4-height)};
}
type ChartInput={width:number;height:number;categories:boolean;labels:readonly string[];series:readonly(readonly number[])[];measure:Measure};
export function chartLayout({width,height,categories,labels,series,measure}:ChartInput){
 const range=valueAxis(series.flat()),values=range.ticks.map(chartNumber);
 const left=width*.04+8+Math.max(0,...(categories?labels.map(label=>chartCategoryLabel(label,measure)):values).map(measure));
 const right=Math.max(left,width*.95),top=8,bottom=Math.max(top,height-28);
 const band=(categories?bottom-top:right-left)/Math.max(1,labels.length);
 const categoryAxis=labels.map((label,index)=>({label,index,position:(categories?bottom: left)+(categories?-1:1)*band*(index+.5)}));
 const required=Math.max(7,1.3*(categories?axisFontSize:Math.max(0,...labels.map(measure))));
 const stride=1+Math.floor(required/(band||1));
 const categoryTicks=categoryAxis.filter(({index})=>index%stride===0||index===labels.length-1);
 const along=(value:number)=> (value-range.min)/(range.max-range.min||1);
 const valueAt=(value:number)=>categories?left+along(value)*(right-left):bottom-along(value)*(bottom-top);
 const zero=valueAt(0);
 const gaps=.1;
 const group=band*(1-Math.max(35-series.length*4,15)/100);
 const barWidth=Math.max(1,group/(series.length+Math.max(0,series.length-1)*gaps));
 const spread=barWidth*(series.length+Math.max(0,series.length-1)*gaps);
 const bars=series.map((values,seriesIndex)=>categoryAxis.map(({index,position})=>{
  const value=valueAt(values[index]??0),offset=seriesIndex*barWidth*(1+gaps)-spread/2;
  return categories?{x:zero,y:position+offset,width:value-zero,height:barWidth}:{x:position+offset,y:zero,width:barWidth,height:value-zero};
 }));
 return {left,right,top,bottom,band,zero,categoryTicks,bars,valueTicks:values.map((label,index)=>({label,position:valueAt(range.ticks[index])}))};
}
export function currencyDecimal(minor:number|bigint,currency:Currency){
 const integer=BigInt(minor),negative=integer<0n,scale=currencyScale[currency];
 const digits=(negative?-integer:integer).toString().padStart(scale+1,"0");
 return (negative?"-":"")+(scale?digits.slice(0,-scale)+"."+digits.slice(-scale):digits);
}
export function categoryStatistics(categories:ReadonlyMap<string,bigint>,currency:Currency){
 return [...categories].sort((first,second)=>first[1]>second[1]?-1:first[1]<second[1]?1:0)
  .slice(0,8).reverse().map(([label,minor])=>({label,amount:currencyDecimal(minor,currency),value:Number(currencyDecimal(minor,currency))}));
}
export function trendStatistics(month:string,days:ReadonlyMap<string,{income:bigint;expense:bigint}>,currency:Currency){
 const parsed=/^([1-9]\d{3})-(0[1-9]|1[0-2])$/.exec(month);
 if(!parsed||month>="9999-12")return [];
 const count=new Date(Date.UTC(Number(parsed[1]),Number(parsed[2]),0)).getUTCDate();
 return Array.from({length:count},(_,index)=>{
  const label=String(index+1).padStart(2,"0"),totals=days.get(month+"-"+label);
  return{label,income:currencyDecimal(totals?.income??0n,currency),expense:currencyDecimal(totals?.expense??0n,currency)};
 });
}
