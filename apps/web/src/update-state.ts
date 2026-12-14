import type {ApplicationUpdate} from './native';

export function hasUpdate(snapshot?:ApplicationUpdate){
 return snapshot?.phase==='available'&&!!snapshot.offer?.version&&snapshot.offer.version!==snapshot.preferences.skippedVersion;
}

export function newerUpdate(current:ApplicationUpdate|undefined,next:ApplicationUpdate){
 return !current||current.sequence<next.sequence?next:current;
}

export function updateNotice(edition?:ApplicationUpdate['edition']){
 switch(edition){
  case 'portable':return 'settings.updatePortable';
  case 'development':case 'debug':return 'settings.updateDevelopment';
  case undefined:return 'settings.updateNAS';
 }
}
