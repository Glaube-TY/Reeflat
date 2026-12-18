import {translate} from '../../../packages/i18n/messages.mts';

export interface SyncAccountState {
 supported:boolean;portal?:string;signedIn:boolean;entitlements:string[];
 account:{accountId:string;emailLabel:string;membership?:'none'|'term'|'permanent';expiresAt?:string|null;membershipState?:'none'|'term_active'|'term_expired'|'permanent'}|null;
 redemptionAvailable?:boolean;authorizationPending?:boolean;
}
const syncDevicePlatforms:Record<string,string>={windows:'Windows',android:'Android',docker:'Docker',web:'Web',linux:'Linux',macos:'macOS',ios:'iOS'};
export function syncDevicePlatform(platform:string):string{
 return Object.hasOwn(syncDevicePlatforms,platform)?syncDevicePlatforms[platform]:platform;
}


export type SyncState = 'saved_local'|'pending_sync'|'confirmed_hub'|'needs_attention';
export const syncStates = {
 saved_local:'sync.savedLocal',pending_sync:'sync.pendingSync',confirmed_hub:'sync.confirmedHub',needs_attention:'sync.needsAttention',
} as const;
export const syncRoutes = {lan:'sync.lanRoute',remote:'sync.remoteRoute',offline:'sync.offlineRoute'} as const;
export interface HubLocation {address:string;remoteAddress?:string;deviceId:string;identity:string}
export interface HubConnection {
 role:'local'|'client'|'hub';state:SyncState;location:HubLocation|null;pendingCount:number;
 activeRoute:keyof typeof syncRoutes;paused:boolean;lastConfirmedAt:string|null;address:string;errorCode:string;canEnable:boolean;canToggle:boolean;hostEnabled:boolean;serverKey?:string;
 canJoinEmptySpace?:boolean;spaceJoinPending?:boolean;joinRejected?:boolean;platform?:string;rebindPlan?:HubRebindPlan;
}
export interface HubRebindPlan {planId:string;address:string;serverKey:string;drafts:number;pending:number;unknown:number;conflicts:number}
export interface HubDevice {id:string;displayName:string;platform:string;available:boolean}
export interface HubMember {id:string;displayName:string;name?:string;status:'approved'|'revoked';current:boolean;generation?:string}
export function syncFailure(code:string,zh:boolean,platform?:string){
 if(code==='scope_denied')return translate(zh,'sync.scopeMismatch');
 if(code==='space_not_empty')return translate(zh,platform==='android'?'sync.spaceNotEmptyMobile':'sync.spaceNotEmptyDesktop');
 if(code==='protocol_version'||code==='426')return translate(zh,'sync.updateHubProtocol');
 if(code==='not_entitled'||code==='entitlement_required')return translate(zh,'sync.hubAccessRequired');
 if(code==='sync_switch_unsettled')return translate(zh,'sync.modeResolveFirst');
 if(code==='epoch_mismatch')return translate(zh,'sync.checkHubEpoch');
 if(code==='device_revoked')return translate(zh,'sync.memberAccessRevoked');
 if(code==='port_unavailable')return translate(zh,'settings.servicePortUnavailable');
 if(code==='conflict')return translate(zh,'sync.hubIdentityDoesNotMatchCheckTheService');
 if(code==='invalid_argument')return translate(zh,'sync.checkHubAddressAndFingerprint');
 if(code==='membership_required')return translate(zh,'sync.hubAccessRequired');
 if(code==='unauthenticated'||code==='authentication_required')return translate(zh,'sync.yourSessionExpiredSignInAgain');
 if(code==='clock_skew')return translate(zh,'sync.stateChangedCheckTheOriginalSpaceYourInput');
 if(code==='forbidden')return translate(zh,'sync.deviceOrAccountAuthorizationDoesNotAllowThis');
 if(code==='unknown')return translate(zh,'sync.theResultIsUnconfirmedTheOriginalRequestAnd');
 return translate(zh,'sync.theDataHubIsUnreachable');
}
