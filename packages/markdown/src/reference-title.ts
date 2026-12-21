export const referenceTitle=(value:string)=>/^rf-(asset):([0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})$/.exec(value);
export const escapeCaption=(value:string)=>value.replace(/[\\[\]]/g,'\\$&').replace(/[\r\n]/g,' ');
export const referenceMarkdown=(id:string,label:string,href:string,image=false)=>(image?'!':'')+'['+escapeCaption(label)+']('+href+' "rf-asset:'+id+'")';
