export function isIconName(name){return typeof name==='string'&&name.length<=64&&/^[a-z][a-z0-9]*(?:[._-][a-z0-9]+)*$/.test(name);}
