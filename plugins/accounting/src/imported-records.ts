import {currencyScale,moneyLimit} from './model';

const currency=Object.keys(currencyScale);
const amount={integer:moneyLimit,positive:true};
const name={text:80},category={text:64,optional:true},origin={text:160,optional:true};
const accountLinks={accountId:{group:'accounts',same:'currency'},targetId:{group:'accounts',same:'currency'}};
const categorized={positive:'amountMinor',oneOf:['category','parts'],absent:['targetId','refundOf']};
const transfer={positive:'amountMinor',required:['targetId'],distinct:['targetId','accountId'],absent:['category','parts','refundOf']};
const accountId={id:true},targetId={id:true,optional:true},day={date:true};

export const projectionSchema={
 packed:'imports',parent:'importId',removed:'removed',origin:'origin',
 groups:{
  accounts:{
   columns:['accountId','name','kind','currency','openingMinor','archived','statement','origin'],
   rules:{name,kind:['cash','bank','credit','other'],currency,openingMinor:{integer:moneyLimit},archived:[true,false],origin},
   facets:{archived:['archived']},
  },
  entries:{
   columns:['entryId','accountId','day','kind','amountMinor','currency','targetId','category','memo','origin','parts','refundOf','occurrence','tags'],
   defaults:{targetId:null,category:null,memo:null},
   sort:'day',links:{...accountLinks,refundOf:{group:'entries',same:'accountId'},'occurrence.scheduleId':{group:'schedules',series:'/occurrence/day'}},
   constraints:{kind:{income:categorized,expense:categorized,transfer,adjustment:{absent:['category','parts','refundOf','targetId','occurrence']},
    refund:{...categorized,absent:['targetId','occurrence'],required:['refundOf']}}},
   allocations:{parts:{key:'category',sum:'amountMinor',maxItems:16,labelLength:64}},
   rules:{day,kind:['expense','income','refund','transfer','adjustment'],currency,amountMinor:{integer:moneyLimit,nonzero:true},accountId,targetId,category,origin,
    memo:{text:240,optional:true},tags:{text:160,optional:true},refundOf:{id:true,optional:true}},
   facets:{account:['accountId','targetId'],kind:['kind'],category:['category','parts.category'],refund:['refundOf'],schedule:['occurrence.scheduleId']},
  },
  budgets:{
   columns:['budgetId','month','currency','amountMinor','category','origin'],
   defaults:{category:null},sort:'month',
   rules:{currency,category,origin,amountMinor:amount},
   facets:{month:['month'],currency:['currency'],category:['category']},
  },
  schedules:{
   columns:['scheduleId','name','day','frequency','active','kind','amountMinor','accountId','currency','targetId','category','origin'],
   defaults:{targetId:null,category:null},
   links:accountLinks,constraints:{kind:{transfer,income:categorized,expense:categorized}},
   rules:{day,name,frequency:['weekly','monthly','yearly'],active:[true,false],kind:['expense','income','transfer'],currency,
    amountMinor:amount,accountId,targetId,category,origin},
   facets:{account:['accountId','targetId'],active:['active']},
  },
 },
};
