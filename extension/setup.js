const api=globalThis.browser??chrome;
const el=id=>document.getElementById(id);
const status=text=>{el("status").textContent=text;};
const site="https://www.papamo.dev", receiver="https://autofill.papamo.dev";
let account, loginTab, exchanging=false, listener, code, codeTimer, linkTimer, expiredTimer;
function step(name) {
  const pages=["signin","sms","email","done"];
  pages.forEach((id,i)=>{
    el(id).hidden=id!==name;
    const item=el("steps").children[i];
    item.classList.toggle("past",i<pages.indexOf(name));
    if(id===name)item.setAttribute("aria-current","step");else item.removeAttribute("aria-current");
  });
  el("who").textContent=account?.username??"";
  el("logout").hidden=!account;
}
function clearConfirmation() {
  clearTimeout(linkTimer);
  el("gmail-dialog").close();
  el("review").hidden=true;
  el("confirm").hidden=true;
  el("confirm").removeAttribute("href");
}
el("review").onclick=()=>el("gmail-dialog").showModal();
el("later").onclick=()=>el("gmail-dialog").close();
el("confirm").onclick=()=>{
  el("gmail-dialog").close();
  el("finish").disabled=false;
  el("gmail-state").textContent="Choose Confirm in the Google tab.";
};
function stop() {
  el("gmail-state").textContent="Connect the receiver to receive Gmail’s confirmation.";
  el("copy").textContent="Copy";
  listener?.abort(); listener=undefined; code=undefined;
  clearTimeout(codeTimer);clearConfirmation();
  el("alias").textContent="";el("copy").disabled=el("finish").disabled=true;
}
function clearAccount() {
  stop();clearTimeout(expiredTimer);account=undefined;step("signin");
}
async function advance() {
  if (!account || account.expires<=Date.now()) {clearAccount();return;}
  const {pair}=await api.storage.session.get("pair");
  if(pair?.server!=="https://na.sms.papamo.dev/free/v1" || pair.subject!==account.subject) {step("sms");return;}
  if(listener)return;
  void listen();
}
async function adopt(grant) {
  clearAccount();account=grant;
  if (!account || account.expires<=Date.now()) {clearAccount();return;}
  expiredTimer=setTimeout(()=>{clearAccount();status("Sign in again to keep receiving email.");},account.expires-Date.now());
  await advance();
}
el("login").onclick=async()=>{
  try{
    if(!await api.permissions.request({origins:[site+"/*",receiver+"/*"]}))return;
    if(loginTab)await api.tabs.remove(loginTab).catch(()=>{});
    const tab=await api.tabs.create({url:"about:blank"});loginTab=tab.id;
    await api.tabs.update(loginTab,{url:site+"/login?product=pautofill"});
    status("Finish signing in on Papamo.");
  }catch{status("Could not open Papamo. Try again.");}
};
api.tabs.onUpdated.addListener(async(id,change,tab)=>{
  if(id!==loginTab || exchanging || change.status!=="complete" || tab.url!==site+"/autofill/connected")return;
  exchanging=true;
  try{
    const [response]=await api.scripting.executeScript({target:{tabId:id},func:async()=>{
      if(location.origin!=="https://www.papamo.dev" || location.pathname!=="/autofill/connected")return;
      const r=await fetch("/login/api/pautofill-account",{method:"POST",credentials:"same-origin",cache:"no-store",redirect:"error",headers:{"Content-Type":"application/json"},body:"{}"});
      if(r.ok)return r.json();
    }});
    const grant=response?.result;
    if(!/^[a-f0-9]{64}$/.test(grant?.token??"") || !grant.subject || !grant.username || !(grant.expires>Date.now()))throw Error();
    const {pair}=await api.storage.session.get("pair");
    if(pair && pair.subject!==grant.subject)await api.storage.session.remove(["pair","signin"]);
    await api.storage.session.set({autofillAccount:grant});loginTab=undefined;
    await api.tabs.remove(id);await adopt(grant);status("");
  }catch{status("Could not connect your Papamo account. Choose Continue to retry.");}
  finally{exchanging=false;}
});
el("sms-connect").onclick=async()=>{
  try {
    if(!await api.permissions.request({origins:[site+"/*","https://na.sms.papamo.dev/*"]}))return;
    if(!await api.runtime.sendMessage({type:"psms:signin"}))throw Error();
    status("Approve or unlock your pSMS inbox when prompted.");
  }catch{status("Could not connect pSMS. Try again.");}
};
api.storage.onChanged.addListener((changes,area)=>{
  if(area!=="session")return;
  if(changes.autofillAccount && !changes.autofillAccount.newValue){clearAccount();return;}
  if(changes.pair && account){
    if(changes.pair.newValue?.subject!==account.subject){stop();step("sms");status("Connect the pSMS inbox for your signed-in account.");}
    else void advance();
  }
});
async function listen(){
  stop();step("email");el("retry").hidden=true;status("Connecting your email alias…");
  const controller=listener=new AbortController();
  const post=(path,body)=>fetch(receiver+path,{method:"POST",headers:{Authorization:"Bearer "+account.token,"Content-Type":"application/json"},body:JSON.stringify({scope:"account",...body}),credentials:"omit",cache:"no-store",redirect:"error",signal:controller.signal});
  try {
    const pair=await crypto.subtle.generateKey({name:"RSA-OAEP",modulusLength:2048,publicExponent:new Uint8Array([1,0,1]),hash:"SHA-256"},false,["wrapKey","unwrapKey"]);
    const publicKey=btoa(String.fromCharCode(...new Uint8Array(await crypto.subtle.exportKey("spki",pair.publicKey))));
    const a=await post("/v1/aliases",{});if(!a.ok)throw Error();
    const {address}=await a.json();const stream=await post("/v1/listen",{publicKey,onboarding:localStorage.getItem("finishedFor")!==account.subject});
    if(!stream.ok)throw Error();if(controller.signal.aborted)return;
    el("gmail-state").textContent="Waiting for Gmail. You can finish setup now.";
    el("alias").textContent=address;el("copy").disabled=el("finish").disabled=false;if(localStorage.getItem("finishedFor")===account.subject)step("done");status("Listening for email.");
    const reader=stream.body.pipeThrough(new TextDecoderStream()).getReader();let buffer="";
    while(true){
      const {done,value}=await reader.read();if(done)break;buffer+=value;
      let i;
      while((i=buffer.indexOf("\n"))>=0){
        const line=buffer.slice(0,i);buffer=buffer.slice(i+1);if(!line)continue;
        const event=await decryptEmailEvent(line,pair.privateKey);
        const ttl=Math.min(300000,event.expires-Date.now());if(controller.signal.aborted||!(ttl>0))continue;
        if(event.kind==="otp"&&/^\d{4,8}$/.test(event.value)){
          clearTimeout(codeTimer);code={id:crypto.randomUUID(),value:event.value,expires:event.expires};
          codeTimer=setTimeout(()=>{code=undefined;},ttl);
          api.runtime.sendMessage({type:"email:arrival"}).catch(()=>{});status("Email code received.");
        }else if(event.kind==="gmail-confirmation"&&/^https:\/\/(mail-settings|mail)\.google\.com\/mail\/vf-(?:[A-Za-z0-9_=-]+|(?:%5B|\[)[A-Za-z0-9_=-]+(?:%5D|\])-[A-Za-z0-9_=-]+)$/.test(event.value)){
          el("gmail-state").textContent="Gmail request ready.";
          step("email");el("gmail").open=true;el("confirm").href=event.value;el("confirm").hidden=false;
          el("finish").disabled=true;
          el("review").hidden=false;
          if (!el("gmail-dialog").open) el("gmail-dialog").showModal();
          clearTimeout(linkTimer);linkTimer=setTimeout(()=>{clearConfirmation();el("finish").disabled=false;el("gmail-state").textContent="Link expired. Resend from Gmail.";},ttl);
          status("");
        }
      }
      if(buffer.length>16384)throw Error();
    }
    throw Error();
  }catch{if(!controller.signal.aborted){stop();step("email");el("retry").hidden=false;status("Disconnected. Reconnect before requesting another code.");}}
}
api.runtime.onMessage.addListener((msg,sender,reply)=>{
  if(!sender.tab && sender.id===api.runtime.id && msg?.type==="setup:sms-mismatch")status("The inbox belongs to a different account. Sign in to pSMS with the same Papamo account and retry.");
  if(sender.tab || sender.id!==api.runtime.id || !code || code.expires<=Date.now())return false;
  if(msg?.type==="email:read")reply({offer:code.id,expires:code.expires});
  if(msg?.type==="email:redeem" && msg.offer===code.id){reply({code:code.value,expires:code.expires});code=undefined;}
  return false;
});
el("copy").onclick=()=>navigator.clipboard.writeText(el("alias").textContent).then(()=>{el("copy").textContent="Copied";},()=>status("Select the alias to copy it."));
el("finish").onclick=async()=>{
  const current=account;
  try {
    const response=await fetch(receiver+"/v1/setup/finish",{method:"POST",headers:{Authorization:"Bearer "+current.token,"Content-Type":"application/json"},body:JSON.stringify({scope:"account"}),credentials:"omit",redirect:"error"});
    if(current!==account)return;
    if(!response.ok)throw Error();
  } catch {status("Could not clear the pending confirmation. Try Finish setup again.");return;}
  clearConfirmation();
  localStorage.setItem("finishedFor",account.subject);step("done");status("Listening for email.");};
el("manage").onclick=()=>step("email");
el("retry").onclick=listen;
el("logout").onclick=async()=>{clearAccount();await api.storage.session.remove(["autofillAccount","pair","signin"]);status("Disconnected from this browser.");};
window.addEventListener("pagehide",stop);
api.storage.session.get("autofillAccount").then(({autofillAccount})=>adopt(autofillAccount));
