import {expect,open,test} from "nsh/test";
import {chartLayout,valueAxis,chartNumber} from "./summary-statistics";

function measure(text:string){
 const widths:Record<string,number>={r:3.96,t:3.36,m:9.96,l:2.64,i:2.64," ":3.36,".":3.36,",":3.36,"-":3.96,s:6,v:6,y:6,c:6,x:6};
 return [...text].reduce((width,character)=>width+(widths[character]??(character.charCodeAt(0)>127?12:6.72)),0);
}
const labels=(count:number)=>Array.from({length:count},(_,index)=>String(index+1).padStart(2,"0"));
const round=(value:number)=>Number(value.toFixed(5));
test("冻结 ECharts 6.1.0 轴标：金额、千分位、零值、负数与窄屏间隔",()=>{
 const cases=[
  {width:440,count:29,values:[[35.2,90,100.36,1045.25],[0,10,120.01,65]],x:["01","03","05","07","09","11","13","15","17","19","21","23","25","27","29"],y:["0","200","400","600","800","1,000","1,200"],bar:[57.52592,132,4.34116,-3.63733],left:55.84},
  {width:260,count:28,values:[[0.1,0.225,0.6],[0.48,0.05]],x:["01","04","07","10","13","16","19","22","25","28"],y:["0","0.1","0.2","0.3","0.4","0.5","0.6"],bar:[36.22118,132,2.62949,-20.66667],left:35.2},
  {width:680,count:31,values:[[0,0],[0]],x:labels(31),y:["0","0.2","0.4","0.6","0.8","1"],bar:[54.58677,132,6.66083,0],left:52},
  {width:440,count:3,values:[[10,20,-35],[-77,100]],x:labels(3),y:["-90","-60","-30","0","30","60","90","120"],bar:[62.5108,78.85714,43.13257,-5.90476],left:45.76},
 ];
 for(const fixture of cases){
  const report=chartLayout({width:fixture.width,height:160,categories:false,labels:labels(fixture.count),series:fixture.values,measure});
  expect(report.categoryTicks.map(tick=>tick.label)).toEqual(fixture.x);
  expect(report.valueTicks.map(tick=>tick.label)).toEqual(fixture.y);
  expect(round(report.left)).toBe(fixture.left);
  const {x,y,width,height}=report.bars[0][0];
  expect([x,y,width,height].map(round)).toEqual(fixture.bar);
 }
 expect(valueAxis([]).ticks).toEqual([]);
 expect(chartNumber(-1244.05)).toBe("-1,244.05");
});
test("冻结 ECharts 6.1.0 分类短长标签、倒序柱、密集标签自动分隔",()=>{
 const reports=[
  {width:440,labels:["small","very long category name over one hundred pixels","large"],series:[[1.25,4.3,13.38]],left:124.12,ticks:["small","very long category name over one hundred pixels","large"],bar:[124.12,97.07333,24.49,28.52]},
  {width:380,labels:["甲","乙","丙","丁","戊","己","庚","辛"],series:[[1,2,3,4,5,6,7,16]],left:35.2,ticks:["甲","丙","戊","庚","辛"],bar:[35.2,118.9025,18.1,10.695]},
 ];
 for(const fixture of reports){
  const report=chartLayout({...fixture,height:160,categories:true,measure});
  expect(round(report.left)).toBe(fixture.left);
  expect(report.categoryTicks.map(tick=>tick.label)).toEqual(fixture.ticks);
  const {x,y,width,height}=report.bars[0][0];
  expect([x,y,width,height].map(round)).toEqual(fixture.bar);
 }
});
test("NSH 原生 canvas 挂载会计分类和日趋势，保留可访问名称",async()=>{
 const app=await open("./ChartWitness.tsx",{width:440,height:340,platform:"windows"});
 try{
  expect(app.accessibility("id:category-chart")?.name).toBe("分类");
  expect(app.accessibility("id:trend-chart")?.name).toBe("日趋势");
  expect(app.layout("id:category-chart")?.height).toBe(160);
  expect(app.layout("id:trend-chart")?.height).toBe(160);
 }finally{app.dispose();}
});
