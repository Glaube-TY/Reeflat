const pending=new Set<symbol>();

export const extensionsSettled=()=>pending.size===0;

export function trackExtensionLoad(onTimeout:()=>void,timeout=15000) {
 const token=Symbol();
 pending.add(token);
 const timer=window.setTimeout(()=>{pending.delete(token);onTimeout();},timeout);
 return ()=>{window.clearTimeout(timer);pending.delete(token);};
}
