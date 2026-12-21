import {calendarDate,dayNumber,isDay} from "../../plugins/journal/src/dates.js";
export {dateInput,timeLabel,dayNumber,isDay} from "../../plugins/journal/src/dates.js";

export const monthStart=(day:number)=>Math.floor(day/100)*100+1;
export function monthEnd(month:number){
 const date=calendarDate(month);
 date.setMonth(date.getMonth()+1,0);
 return dayNumber(date);
}
export function moveMonth(day:number,offset:number){
 const date=calendarDate(monthStart(day));
 date.setMonth(date.getMonth()+offset);
 const month=dayNumber(date);
 return isDay(month)?month+Math.min(day%100,monthEnd(month)%100)-1:null;
}
export function moveDay(day:number,offset:number){
 const date=calendarDate(day);
 date.setDate(date.getDate()+offset);
 const target=dayNumber(date);
 return isDay(target)?target:null;
}
export function monthWeeks(month:number,fixed=false){
 const start=monthStart(month),before=(calendarDate(start).getDay()+6)%7;
 return Array.from({length:fixed?6:Math.ceil((before+monthEnd(start)%100)/7)},(_,row)=>
  Array.from({length:7},(_,column)=>moveDay(start,row*7+column-before)));
}
export function parseDay(value:string){
 const day=Number(value.replaceAll("-",""));
 return /^\d{4}-\d\d-\d\d$/.test(value)&&isDay(day)?day:null;
}
export function parseTime(value:string){
 return /^([01]\d|2[0-3]):[0-5]\d$/.test(value)?Number(value.slice(0,2))*60+Number(value.slice(3)):null;
}
export const months="January February March April May June July August September October November December".split(" ");
export const weekdays="Monday Tuesday Wednesday Thursday Friday Saturday Sunday".split(" ");
export function dayLabel(day:number,locale:"zh"|"en"){
 const year=Math.floor(day/10000),month=Math.floor(day/100)%100,weekday=(calendarDate(day).getDay()+6)%7;
 return locale==="zh"?year+"年"+month+"月"+day%100+"日星期"+"一二三四五六日"[weekday]:weekdays[weekday]+", "+months[month-1]+" "+day%100+", "+year;
}
export function blend(a:string,b:string,ratio:number){
 const value=(color:string,i:number)=>parseInt(color.slice(i,i+2),16);
 return "#"+[1,3,5].map(i=>Math.round(value(a,i)*ratio+value(b,i)*(1-ratio)).toString(16).padStart(2,"0")).join("");
}
