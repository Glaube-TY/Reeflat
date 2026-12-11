export interface ResourceDisplay {sort:'default'|'name'|'type';descending:boolean;iconSize:'small'|'medium'|'large';flow:'row'|'column'}
export const defaultResourceDisplay:Readonly<ResourceDisplay>;
export function resourceDisplay(value?:Record<string,unknown>):ResourceDisplay;
