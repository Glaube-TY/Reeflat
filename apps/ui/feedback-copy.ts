import {translate,type Language} from "./language";

const updateOutcomes:Readonly<Record<string,string>>={
 verified:"settings.postVerified",incomplete:"settings.postIncomplete",
 safe_mode_automatic:"settings.postSafeAutomatic",safe_mode_manual:"settings.postSafeManual"
};
export function postUpdateText(locale:Language,notice:{targetVersion:string;outcome:string}){
 const key=Object.hasOwn(updateOutcomes,notice.outcome)?updateOutcomes[notice.outcome]:"settings.postUnconfirmed";
 return translate(locale,key,[notice.targetVersion]);
}
export function panelOpenFailure(locale:Language,title:string,reason:unknown){
 const code=reason&&typeof reason==="object"&&"code" in reason&&typeof reason.code==="string"?reason.code:"";
 const key=code==="denied"||code==="permission"||code==="permission_denied"||code==="plugin_denied"?"workbench.panelOpenDenied":
  code==="plugin_outcome_unknown"||code==="unknown"?"workbench.panelOpenUnconfirmed":"workbench.panelOpenFailed";
 return translate(locale,key,[title]);
}
export function actionFailureText(locale:Language,text:string){
 switch(text){
 case "view_unavailable":return translate(locale,"workbench.viewUnavailable");
 case "plugin_outcome_unknown":case "unknown":return translate(locale,"workbench.actionUnconfirmed");
 case "main_view_required":return translate(locale,"workbench.openOriginalPanel");
 case "cancelled":return translate(locale,"workbench.actionCancelled");
 case "operation_failed":return translate(locale,"workbench.actionFailed");
 case "created_not_selected":return locale==="zh"?"工作区已创建。请从侧栏切换。":"Workspace created. Select it in the sidebar.";
 case "saved_refresh_failed":return locale==="zh"?"更改已保存。请重新打开工作区核对布局。":"Saved. Reopen the workspace to check the layout.";
 case "protected_input":return locale==="zh"?"请先在设置中核对保留的更改。":"Review retained changes in Settings first.";
 case "conflict":return locale==="zh"?"当前内容已更改。请核对后再提交。":"The content changed. Review it before submitting.";
 default:return translate(locale,"workbench.actionFailed");
 }
}
