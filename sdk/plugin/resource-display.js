export const defaultResourceDisplay = Object.freeze({sort:'default',descending:false,iconSize:'medium',flow:'row'});
export function resourceDisplay(value = {}) {
 const result = {...defaultResourceDisplay};
 for (const [key, choices] of Object.entries({sort:['default','name','type'],iconSize:['small','medium','large'],flow:['row','column']})) {
  if (value[key] !== undefined) { if (!choices.includes(value[key])) throw Error('invalid_resource_display'); result[key] = value[key]; }
 }
 if (value.descending !== undefined) { if (typeof value.descending !== 'boolean') throw Error('invalid_resource_display'); result.descending = value.descending; }
 return result;
}
