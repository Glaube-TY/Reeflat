import {useEffect,useRef} from 'react';
import {init,use} from 'echarts/core';
import {BarChart} from 'echarts/charts';
import {GridComponent,TooltipComponent} from 'echarts/components';
import {CanvasRenderer} from 'echarts/renderers';
import {decimal,monthRange,type Currency,type MonthlyTotals} from './model';

use([BarChart,GridComponent,TooltipComponent,CanvasRenderer]);

export default function CategoryChart({currency,categories,label,days,month,income,expense}:{
 currency:Currency;label:string;categories?:Map<string,bigint>;days?:Map<string,MonthlyTotals>;month?:string;income?:string;expense?:string;
}){
 const container=useRef<HTMLDivElement>(null);
 useEffect(()=>{
  const element=container.current!;
  const chart=init(element),style=getComputedStyle(element);
  const values=categories?[...categories].sort((a,b)=>a[1]>b[1]?-1:a[1]<b[1]?1:0).slice(0,8).reverse():[];
  const axisColor=style.getPropertyValue('--rf-text-secondary').trim();
  const accents=style.getPropertyValue('--rf-accent').trim(),debit=style.getPropertyValue('--rf-danger').trim();
  const grid={left:'4%',right:'5%',top:8,bottom:8,containLabel:true};
  const span=monthRange(month);
  const dates=span?Array.from({length:Math.round((Date.parse(span[1])-Date.parse(span[0]))/86400000)},(_,i)=>month+'-'+String(i+1).padStart(2,'0')):[];
  chart.setOption(categories?{animation:false,grid,
   tooltip:{trigger:'axis',renderMode:'richText'},xAxis:{type:'value',show:false},
   yAxis:{type:'category',data:values.map(([category])=>category),axisLabel:{color:axisColor,width:100,overflow:'truncate'},axisLine:{show:false},axisTick:{show:false}},
   series:[{type:'bar',data:values.map(([,value])=>Number(decimal(value,currency))),itemStyle:{color:accents}}]}:
   {animation:false,grid,tooltip:{trigger:'axis',renderMode:'richText'},
    xAxis:{type:'category',data:dates.map(date=>date.slice(-2)),axisLabel:{color:axisColor}},yAxis:{type:'value',axisLabel:{color:axisColor}},
    series:[{name:income,type:'bar',data:dates.map(day=>Number(decimal(days?.get(day)?.income??0n,currency))),itemStyle:{color:accents}},
     {name:expense,type:'bar',data:dates.map(day=>Number(decimal(days?.get(day)?.expense??0n,currency))),itemStyle:{color:debit}}]});
  const observer=new ResizeObserver(()=>{if(element.clientWidth&&element.clientHeight)chart.resize();});observer.observe(element);
  return()=>{observer.disconnect();chart.dispose();};
 },[currency,categories,days,month,income,expense]);
 return <div role="img" aria-label={label} className={categories?'accounting-chart':'accounting-trend'} ref={container}/>;
}
