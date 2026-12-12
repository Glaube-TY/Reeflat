export const mobileHome={
 schema:1,
 icons:['notes/main','tasks/main','calendar/main','journal/main','accounting/main','capsules/main','launcher/main','assistant/main','welcome/main'],
 cards:[
  {id:'01a26a67-56b1-7731-9854-24788fb61643',view:'notes/recent',size:'W'},
  {id:'01a26a67-56b7-7c09-9c1f-1751f48d50d1',view:'tasks/today',size:'S'},
  {id:'01a26a67-56b7-742e-a022-af5f43f29541',view:'notes/favorites',size:'S'},
 ],
 tabs:['notes/main','tasks/main','calendar/main'],
} as const;

const waiting:(()=>void)[]=[];
let opening=0;
export async function reserveCardOpen(){
 if(opening<2)opening++;
 else await new Promise<void>(resolve=>waiting.push(resolve));
 let reserved=true;
 return ()=>{
  if(!reserved)return;
  reserved=false;
  const next=waiting.shift();
  if(next)next();else opening--;
 };
}
