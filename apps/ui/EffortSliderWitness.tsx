import {View,cleanup,host,mount,signal} from "nsh";
import {EffortSlider} from "../../plugins/assistant/src/EffortSlider";

mount(()=>{
 const selected=signal("low"),visible=signal(true);
 const request=globalThis.requestAnimationFrame,cancel=globalThis.cancelAnimationFrame;
 const pending=new Set<number>();
 let requests=0,callbacks=0;
 globalThis.requestAnimationFrame=draw=>{
  requests++;
  const ticket=request(time=>{pending.delete(ticket);callbacks++;draw(time);});
  pending.add(ticket);
  return ticket;
 };
 globalThis.cancelAnimationFrame=ticket=>{
  if(ticket!==undefined)pending.delete(ticket);
  cancel(ticket);
 };
 cleanup(()=>{globalThis.requestAnimationFrame=request;globalThis.cancelAnimationFrame=cancel;});
 cleanup(host.on("sample",()=>host.post("ready",{requests,callbacks,pending:pending.size,selected:selected()})));
 cleanup(host.on("close",()=>visible.set(false)));
 return <View>{visible()&&<EffortSlider dark={false} zh touch={false} stops={["","low","high"]} value={selected()} onChange={selected.set}/>}</View>;
});
