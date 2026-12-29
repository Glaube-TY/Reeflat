import {View,Text,signal,Canvas,effect,lifecycle,reduceMotion,type CanvasRenderingContext2D} from "nsh";
import {Slider} from "nsh/base";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {translate as translateUI, type MessageKey} from '../i18n/messages.mts';
export const effortLevels=['none','minimal','low','medium','high','xhigh','max'] as const;
const effortLabels:Record<string,readonly [MessageKey,MessageKey]>={
 '':["assistant.effort.default", "assistant.effort.defaultShort"],
 none:["assistant.effort.none", "assistant.effort.noneShort"],
 minimal:["assistant.effort.minimal", "assistant.effort.minimalShort"],
 low:["assistant.effort.low", "assistant.effort.lowShort"],
 medium:["assistant.effort.medium", "assistant.effort.mediumShort"],
 high:["assistant.effort.high", "assistant.effort.highShort"],
 xhigh:["assistant.effort.xhigh", "assistant.effort.xhighShort"],
 max:["assistant.effort.max", "assistant.effort.maxShort"],
};

export function effortLabel(effort:string|undefined,zh:boolean,compact=false){
 return translateUI(zh, (effortLabels[effort??'']??effortLabels[''])[compact?1:0]);
}


const trackHeight=30,thumbInset=16;
const clamp=(value:number,min:number,max:number)=>Math.min(max,Math.max(min,value));
const hue=(ratio:number)=>210+ratio*ratio*63;
const stars=Array.from({length:64},(_,index)=>({
 x:(index*.61803398875)%1,y:2+((index*.41421356237)%1)*26,
 radius:.32+(index%5)*.13,alpha:.23+(index%7)*.062,speed:.4+(index%9)*.14,
}));

function paintTrack(context:CanvasRenderingContext2D,width:number,ratio:number,phase:number,maximum:number,dark:boolean){
 const travel=Math.max(0,width-2*thumbInset);
 const fill=Math.min(width,2*thumbInset+ratio*travel);
 const color=hue(ratio),lightness=dark?37:44;
 context.clearRect(0,0,width,trackHeight);
 context.save();
 context.beginPath();context.roundRect(0,0,fill,trackHeight,trackHeight/2);context.clip();
 const gradient=context.createLinearGradient(0,0,fill,trackHeight);
 gradient.addColorStop(0,'hsl('+Math.max(210,color-15)+' 23% '+(lightness-10)+'%)');
 gradient.addColorStop(1,'hsl('+color+' 39% '+(lightness+11*ratio)+'%)');
 context.fillStyle=gradient;context.fillRect(0,0,fill,trackHeight);
 for(let band=0;band<7;band++){
  const bandWidth=Math.max(11,fill*.19),x=((band+1)*fill/8+(phase*.24)%11)-6;
  context.save();context.translate(x,trackHeight/2);context.rotate(-.56);
  const glow=context.createLinearGradient(-bandWidth/2,0,bandWidth/2,0);
  glow.addColorStop(0,'transparent');glow.addColorStop(.53,'hsla('+(color+13)+' 85% 87% / '+(.06+ratio*.05)+')');glow.addColorStop(1,'transparent');
  context.fillStyle=glow;context.fillRect(-bandWidth/2,-trackHeight,bandWidth,2*trackHeight);context.restore();
 }
 context.fillStyle='white';
 for(const star of stars){
  context.globalAlpha=star.alpha;
  context.beginPath();context.arc((star.x*fill+phase*star.speed)%fill,star.y,star.radius,0,Math.PI*2);context.fill();
 }
 context.restore();
 context.fillStyle=dark?'rgba(255,255,255,.23)':'rgba(34,48,67,.23)';
 for(let stop=1;stop<=maximum;stop++){
  const point=thumbInset+travel*stop/maximum;
  if(point<=fill+1)continue;
  context.beginPath();context.arc(point,trackHeight/2,.85,0,Math.PI*2);context.fill();
 }
}

type Spring={value:number;velocity:number};
function advanceSpring(spring:Spring,target:number,seconds:number,limit=false){
 const distance=target-spring.value;
 spring.velocity+=(400*distance-23*spring.velocity)*seconds;
 const value=spring.value+spring.velocity*seconds;
 if((limit&&distance*(target-value)<=0)||Math.abs(target-value)<.0003&&Math.abs(spring.velocity)<.01){
  spring.value=target;spring.velocity=0;
 }else spring.value=value;
}

export function EffortSlider(p:{dark:boolean;stops:string[];value:string;zh:boolean;touch:boolean;onChange:(value:string)=>void}){
 const preview=signal<number|undefined>(undefined);
 const selected=()=>Math.max(0,p.stops.indexOf(p.value));
 const maximum=()=>Math.max(1,p.stops.length-1);
 const target=()=>(preview()??selected())/maximum();
 const position={value:target(),velocity:0};
 const frame=signal({ratio:position.value,phase:0});
 effect(()=>{
  const ratio=target();
  if(reduceMotion()||lifecycle()!=="active"){
   position.value=ratio;position.velocity=0;frame.set({ratio,phase:0});
   return;
  }
  if(position.value===ratio)return;
  let previous=0,phase=0,id=0;
  function draw(time:number){
   const seconds=previous?clamp((time-previous)/1000,.001,.033):1/60;
   previous=time;
   advanceSpring(position,ratio,seconds,true);
   phase+=seconds*(8+18*position.value);
   frame.set({ratio:clamp(position.value,0,1),phase});
   if(position.value!==ratio)id=requestAnimationFrame(draw);
  }
  id=requestAnimationFrame(draw);
  return ()=>cancelAnimationFrame(id);
 });
 const title=()=>translateUI(p.zh,"assistant.reasoningEffort");
 function commit(index:number){
  preview.set(undefined);
  if(index!==selected())p.onChange(p.stops[index]);
 }
 return <View style={{gap:4,paddingTop:8,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
  <Text style={{fontSize:12,color:theme()["text-muted"]}}>{title()}</Text>
  <View class="justify-center" style={{height:p.touch?44:30}}>
   <Canvas style={{width:"100%",height:30,borderRadius:15,backgroundColor:theme()["border-soft"],pointerEvents:"none"}} draw={(context,size)=>{
    const {ratio,phase}=frame();
    if(size.width<=0)return;
    paintTrack(context,size.width,ratio,phase,maximum(),p.dark);
    context.fillStyle="#ffffff";context.beginPath();context.arc(thumbInset+ratio*Math.max(0,size.width-2*thumbInset),15,13,0,Math.PI*2);context.fill();
   }}/>
   <Slider accessibilityLabel={title()} value={preview()??selected()} min={0} max={maximum()} step={1} style={{position:"absolute",left:0,right:0,top:0,bottom:0,paddingHorizontal:16}} trackStyle={{height:30,backgroundColor:"transparent"}} indicatorStyle={{backgroundColor:"transparent"}} thumbStyle={{height:p.touch?44:26,width:p.touch?44:26,backgroundColor:"transparent"}} onChange={event=>preview.set(Number(event.value))} onChangeEnd={event=>commit(Number(event.value))}/>
  </View>
  <View class="flex-row flex-wrap justify-between">
   {p.stops.map((stop,index)=><View role="button" accessibilityLabel={effortLabel(stop,p.zh)} onPress={()=>commit(index)} class="items-center justify-center" style={{minWidth:p.touch?44:30,height:p.touch?44:26}}>
    <Text style={{fontSize:12,color:index===(preview()??selected())?theme().accent:theme()["text-secondary"]}}>{effortLabel(stop,p.zh,true)}</Text>
   </View>)}
  </View>
 </View>;
}
