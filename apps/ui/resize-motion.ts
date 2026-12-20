import type {ResizeDirection} from './layout';
const square=[[-5,0],[-5,-3.5],[-3.5,-5],[3.5,-5],[5,-3.5],[5,0],[5,3.5],[3.5,5],[-3.5,5],[-5,3.5]];
const arrow=[[-11,0],[-4,-7],[-4,-3],[4,-3],[4,-7],[11,0],[4,7],[4,3],[-4,3],[-4,7]];
const angles:Record<ResizeDirection,number>={left:0,right:0,top:90,bottom:90,topLeft:45,bottomRight:45,topRight:-45,bottomLeft:-45};
export function resizePoints(direction:ResizeDirection,value:number):string{
 const radians=angles[direction]*Math.PI/180,c=Math.cos(radians),s=Math.sin(radians);
 return square.map(([x,y],i)=>{const [a,b]=arrow[i];return [(x+(a*c-b*s-x)*value).toFixed(4),(y+(a*s+b*c-y)*value).toFixed(4)].join(',');}).join(' ');
}
export function resizeSpring(value:number,velocity:number,target:number,elapsed:number){
 const dt=Math.min(.032,Math.max(0,elapsed))/4;
 for(let i=0;i<4;i++){velocity+=(550*(target-value)-34*velocity)*dt;value+=velocity*dt;}
 const resting=Math.abs(target-value)+Math.abs(velocity)<.002;
 return {value:resting?target:value,velocity:resting?0:velocity,resting};
}
