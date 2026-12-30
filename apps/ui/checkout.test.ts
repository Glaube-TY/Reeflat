import {test,expect} from "nsh/test";
import {checkoutChannel,checkoutSession,type Offer,type Order} from "./checkout";
import {changesAuthorization} from "./workbench";

const coverage={state:"none",endsAt:null} as const;
function pending():Order{
 return {accountId:"owner",checkoutId:"order",expiresAt:"2030-01-01T00:02:00.000Z",serverTime:"2030-01-01T00:00:00.000Z",coverage,revision:2,state:"pending_action",paymentStatus:null,grantStatus:null,nextCheckAfter:null};
}
function fixture(channel:ReturnType<typeof checkoutChannel>="qr"){
 const offer:Offer={accountId:"owner",coverage,offerRevision:"price",channels:[{channelId:"vibe_pay"}],activeIntent:null};
 const status=pending(),calls:string[]=[],inputs:object[]=[];
 let opens=0,refreshes=0;
 const session=checkoutSession(channel,async <T>(op:string,fields?:object)=>{
  calls.push(op);inputs.push(fields??{});
  if(op==="checkout.offer")return offer as T;
  if(op==="checkout.start")return {...status,action:{qrPngBase64:"issued",ticketExpiresAt:status.expiresAt}} as T;
  return {...status} as T;
 },async id=>{expect(id).toBe("order");opens++;},async()=>{refreshes++;});
 return {session,offer,status,calls,inputs,opens:()=>opens,refreshes:()=>refreshes};
}
test("报价和查单不影响授权，局域网和无通道不可新购",async()=>{
 for(const name of ["offer","status"])expect(changesAuthorization("platform.account.checkout."+name)).toBe(false);
 expect(changesAuthorization("platform.account.checkout.start")).toBe(true);
 expect(checkoutChannel({browser:true,desktop:true,origin:"http://example.invalid"})).toBe("restricted");
 expect(checkoutChannel({browser:true,origin:"https://example.invalid"})).toBe("qr");
 expect(checkoutChannel({android:true})).toBe("browser");
 const web=fixture("restricted");
 await web.session.enter("owner");await web.session.run("start");
 expect(web.calls).toEqual(["checkout.offer"]);web.session.reset();
 const {session,offer}=fixture();
 offer.channels=[];await session.enter("owner");expect(session.canBuy()).toBe(false);
 offer.channels=[{channelId:"vibe_pay"}];offer.coverage={state:"term_active",endsAt:"2030-01-01T00:00:00.000Z"};
 await session.enter("owner");expect(session.canBuy()).toBe(true);
 offer.coverage={state:"permanent",endsAt:null};await session.enter("owner");expect(session.canBuy()).toBe(false);
 session.reset();
});
test("扫码轮询保留原码，拒绝旧修订，发权后只刷新一次",async()=>{
 const {session,status,refreshes,calls}=fixture();
 await session.enter("owner");await session.run("start");
 expect(session.qr()).toBe("data:image/png;base64,issued");
 await session.run("start");await session.run("status");
 status.revision=1;status.state="review_required";await session.run("status");
 expect(session.qr()).toBe("data:image/png;base64,issued");
 expect(calls).toEqual(["checkout.offer","checkout.start","checkout.status","checkout.status"]);
 status.revision=3;status.state="confirmed";status.paymentStatus="paid";status.grantStatus="pending";
 await session.run("confirm");expect(session.stage()).toBe("granting");expect(session.qr()).toBe("");expect(refreshes()).toBe(0);
 await session.run("start");expect(session.canBuy()).toBe(false);
 status.revision++;status.grantStatus="granted";await session.run("confirm");await session.run("status");
 expect(session.paid()).toBe(true);expect(refreshes()).toBe(1);
 session.reset();
});
test("手机回前台核对原单，重新开票复用请求号",async()=>{
 const {session,offer,calls,inputs,opens}=fixture("browser");
 offer.activeIntent=pending();offer.pendingRequest={requestId:"same",checkoutId:"order",offerRevision:"price"};
 await session.enter("owner");expect(session.canBuy()).toBe(false);
 await session.run("start");expect(opens()).toBe(1);expect(session.qr()).toBe("");
 session.visibility(false);session.visibility(true);session.visibility(true);await Promise.resolve();await Promise.resolve();
 expect(calls).toEqual(["checkout.offer","checkout.start","checkout.confirm"]);
 expect(inputs[2]).toEqual({checkoutId:"order"});
 await session.run("start");expect(inputs[3]).toEqual(inputs[1]);expect(opens()).toBe(2);
 session.reset();
});
test("待核、过期和退出都停止付款，离页忽略回包",async()=>{
 const {session,offer,status,calls}=fixture();
 offer.pendingRequest={requestId:"saved",offerRevision:"price"};
 await session.enter("owner");expect(session.canBuy()).toBe(false);
 status.state="review_required";await session.run("confirm");
 expect(session.stage()).toBe("review");expect(session.canBuy()).toBe(false);
 status.state="expired";await session.run("status");expect(session.stage()).toBe("expired");expect(session.canContinue()).toBe(false);
 session.reset();await session.run("status");expect(calls.length).toBe(3);
 const first=session.enter("owner");await session.enter("other");await first;
 expect(session.offer()).toBe(null);expect(session.qr()).toBe("");session.reset();
});
test("入口超时后清空码图，退到后台不再查询",async()=>{
 const {session,status,calls}=fixture();
 status.expiresAt=status.serverTime;status.nextCheckAfter=1;
 await session.enter("owner");await session.run("start");
 expect(session.seconds()).toBe(0);expect(session.qr()).toBe("");
 session.visibility(false);await session.run("status");
 expect(calls).toEqual(["checkout.offer","checkout.start"]);
 session.reset();
});
