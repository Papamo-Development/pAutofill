const api=globalThis.browser??chrome;
const el=id=>document.getElementById(id);
const status=text=>{el("status").textContent=text;};
const site="https://www.papamo.dev", receiver="https://autofill.papamo.dev";
let account, loginTab, exchanging=false, listener, code, codeTimer, linkTimer, expiredTimer;
let earlySuggestion, addingInbox=false;
const sample = el("test-code");
function renderDigits() {
  sample.value = sample.value.replace(/\D/g,"");
  document.querySelectorAll(".otp-digits span").forEach((box,index)=>{
    box.textContent=sample.value[index] || "";
    box.classList.toggle("active",index===Math.min(sample.selectionStart ?? 0,5));
  });
}
sample.addEventListener("input",renderDigits);
sample.addEventListener("selectionchange",renderDigits);
sample.addEventListener("focus",renderDigits);
function verifiedInboxes() {
  if (!account) return [];
  const prefix = "verifiedInbox:" + account.subject + ":";
  return Object.keys(localStorage).filter(key => key.startsWith(prefix)).map(key => key.slice(prefix.length)).sort();
}
function hasVerifiedEmail() {
  return !!account && (localStorage.getItem("emailVerifiedFor") === account.subject || verifiedInboxes().length > 0);
}
function step(name) {
  if (name === "email" || name === "done") {
    const inboxes = verifiedInboxes();
    const list = el(name === "email" ? "email-inboxes" : "verified-inboxes");
    list.replaceChildren(...inboxes.map(address => {
      const row = document.createElement("li");
      const label=document.createElement("span");
      label.textContent=address;
      const remove=document.createElement("button");
      remove.type="button";
      remove.className="remove-inbox";
      remove.textContent="−";
      remove.setAttribute("aria-label","Remove "+address);
      remove.onclick=()=>{
        if(!window.confirm("Remove "+address+" from verified inboxes on this device? Your email provider’s forwarding settings will stay in place."))return;
        localStorage.removeItem("verifiedInbox:"+account.subject+":"+address);
        if(!verifiedInboxes().length){
          if(localStorage.getItem("emailVerifiedFor")===account.subject)localStorage.removeItem("emailVerifiedFor");
          void listen(true);
        }else{
          step(name);
          status("Removed "+address+".");
          (list.querySelector("button") ?? el("manage")).focus();
        }
      };
      row.append(label,remove);
      return row;
    }));
    el("existing-inboxes").hidden = !inboxes.length;
    el("skip-inbox").hidden = !hasVerifiedEmail();
  }
  const pages=["signin","sms","email","send","verify","done"];
  pages.forEach((id,i)=>{
    el(id).hidden=id!==name;
    const item=el("steps").children[i];
    item.classList.toggle("past",i<pages.indexOf(name));
    if(id===name)item.setAttribute("aria-current","step");else item.removeAttribute("aria-current");
  });
  el("who").textContent=account?.username??"";
  el("setup-account").hidden=!account;
  el("setup-account").open=false;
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
el("confirm").addEventListener("destination-opened",()=>{
  el("gmail-dialog").close();
  el("finish").disabled=false;
  el("gmail-state").textContent="Choose Confirm in the Google tab.";
});
function stop() {
  el("retry").hidden=true;
  earlySuggestion=undefined;
  window.setupAutofill.clear();
  el("test-code").value="";
  renderDigits();
  el("test-email").value="";
  el("test-send").disabled=el("test-email").disabled=el("test-back").disabled=false;el("test-send").removeAttribute("aria-busy");
  el("gmail-state").textContent="Connect the receiver to receive Gmail’s confirmation.";
  el("copy").textContent="Copy";
  listener?.abort(); listener=undefined; code=undefined;
  clearTimeout(codeTimer);clearConfirmation();
  el("alias").textContent="";el("copy").disabled=el("finish").disabled=true;
}
function clearAccount() {
  stop();clearTimeout(expiredTimer);account=undefined;step("signin");
}
async function advance(autoConnect=false) {
  if (!account || account.expires<=Date.now()) {clearAccount();return;}
  const {pair}=await api.storage.session.get("pair");
  if(pair?.server!=="https://na.sms.papamo.dev/free/v1" || pair.subject!==account.subject) {
    step("sms");
    const access={origins:[site+"/*","https://na.sms.papamo.dev/*"]};
    if(autoConnect && await api.permissions.contains(access)){
      status("Checking your pVault inbox…");
      if(!await api.runtime.sendMessage({type:"psms:signin",quiet:true}).catch(()=>false))
        status("Choose Connect inbox to continue.");
    }
    return;
  }
  if(listener)return;
  void listen();
}
async function adopt(grant) {
  clearAccount();account=grant;
  if (!account || account.expires<=Date.now()) {clearAccount();return;}
  expiredTimer=setTimeout(()=>{clearAccount();status("Sign in again to keep receiving email.");},account.expires-Date.now());
  await advance(true);
}
el("login").onclick=async()=>{
  try{
    if(!await api.permissions.request({origins:[site+"/*",receiver+"/*"]}))return;
    if(loginTab)await api.tabs.remove(loginTab).catch(()=>{});
    const tab=await api.tabs.create({url:"about:blank",active:true});loginTab=tab.id;
    await api.tabs.update(loginTab,{url:site+"/login?product=pautofill",active:true});
    await api.windows.update(tab.windowId,{focused:true});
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
    status("Approve or unlock your pVault inbox when prompted.");
  }catch{status("Could not connect pVault. Try again.");}
};
api.storage.onChanged.addListener((changes,area)=>{
  if(area!=="session")return;
  if(changes.autofillAccount && !changes.autofillAccount.newValue){clearAccount();return;}
  if(changes.pair && account){
    if(changes.pair.newValue?.subject!==account.subject){stop();step("sms");status("Connect the pVault inbox for your signed-in account.");}
    else void advance();
  }
});
async function listen(addInbox=false){
  addingInbox=addInbox;
  stop();step(addInbox!==true && hasVerifiedEmail() ? "done" : "email");el("retry").hidden=true;status("Connecting your email alias…");
  const controller=listener=new AbortController();
  const post=(path,body)=>fetch(receiver+path,{method:"POST",headers:{Authorization:"Bearer "+account.token,"Content-Type":"application/json"},body:JSON.stringify({scope:"account",...body}),credentials:"omit",cache:"no-store",redirect:"error",signal:controller.signal});
  try {
    const pair=await crypto.subtle.generateKey({name:"RSA-OAEP",modulusLength:2048,publicExponent:new Uint8Array([1,0,1]),hash:"SHA-256"},false,["wrapKey","unwrapKey"]);
    const publicKey=btoa(String.fromCharCode(...new Uint8Array(await crypto.subtle.exportKey("spki",pair.publicKey))));
    const a=await post("/v1/aliases",{});if(!a.ok)throw Error();
    const {address}=await a.json();if(controller.signal.aborted)return;
    localStorage.setItem("emailAlias:"+account.subject,address);
    const stream=await post("/v1/listen",{publicKey,onboarding:addInbox===true || !hasVerifiedEmail()});
    if(!stream.ok)throw Error();if(controller.signal.aborted)return;
    el("gmail-state").textContent="Waiting for Gmail’s confirmation.";
    el("alias").textContent=address;el("copy").disabled=el("finish").disabled=false;if(addInbox!==true && hasVerifiedEmail())step("done");status("Listening for email.");
    const reader=stream.body.pipeThrough(new TextDecoderStream()).getReader();let buffer="";
    while(true){
      const {done,value}=await reader.read();if(done)break;buffer+=value;
      let i;
      while((i=buffer.indexOf("\n"))>=0){
        const line=buffer.slice(0,i);buffer=buffer.slice(i+1);if(!line)continue;
        const event=await decryptEmailEvent(line,pair.privateKey);
        const ttl=Math.min(300000,event.expires-Date.now());if(controller.signal.aborted||!(ttl>0))continue;
        if(event.kind==="setup-code" && (!el("verify").hidden || (!el("send").hidden && el("test-send").disabled)) && /^\d{6}$/.test(event.value) && /^[a-f0-9]{48}$/.test(event.proof)){
          void recentCodes.add([{owner:"account:"+account.subject,source:"Email",label:event.sender??"pAutofill test",code:event.value,expires:event.expires}]).catch(()=>{});
          const offer=()=>{
          if(event.expires<=Date.now())return;
          status("Click the suggestion to fill the sample code.");
          window.setupAutofill.show(el("test-code"),{code:event.value,sender:"pAutofill",verified:true,expires:event.expires},async()=>{
            try {
              const response=await post("/v1/setup/verify",{proof:event.proof});
              if(controller.signal.aborted)return;
              if(!response.ok)throw Error();
              if(response.status===200){
                const {email}=await response.json();
                if(controller.signal.aborted)return;
                if(typeof email==="string") localStorage.setItem("verifiedInbox:"+account.subject+":"+email,"1");
              }
              el("test-code").value="";el("test-email").value="";
              localStorage.setItem("emailVerifiedFor",account.subject);
              addingInbox=false;clearConfirmation();step("done");status("Email autofill verified.");
            } catch {if(!controller.signal.aborted)status("Verification failed. Send a new test code.");}
          });
          renderDigits();
          };
          if(el("verify").hidden)earlySuggestion=offer;else offer();
        }else if(event.kind==="otp"&&/^\d{4,8}$/.test(event.value)){
          void recentCodes.add([{owner:"account:"+account.subject,source:"Email",label:event.sender??"",code:event.value,expires:event.expires}]).catch(()=>{});
          clearTimeout(codeTimer);code={id:crypto.randomUUID(),value:event.value,expires:event.expires};
          codeTimer=setTimeout(()=>{code=undefined;},ttl);
          api.runtime.sendMessage({type:"email:arrival"}).catch(()=>{});status("Email code received.");
        }else if(event.kind==="gmail-confirmation"&&el("done").hidden&&/^https:\/\/(mail-settings|mail)\.google\.com\/mail\/vf-(?:[A-Za-z0-9_=-]+|(?:%5B|\[)[A-Za-z0-9_=-]+(?:%5D|\])-[A-Za-z0-9_=-]+)$/.test(event.value)){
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
  }catch{if(!controller.signal.aborted){stop();step(!addingInbox && hasVerifiedEmail()?"done":"email");el("retry").hidden=false;status("Disconnected. Reconnect before requesting another code.");}}
}
api.runtime.onMessage.addListener((msg,sender,reply)=>{
  if(!sender.tab && sender.id===api.runtime.id && msg?.type==="setup:sms-mismatch")status("The inbox belongs to a different account. Sign in to pVault with the same Papamo account and retry.");
  if(sender.tab || sender.id!==api.runtime.id || !code || code.expires<=Date.now())return false;
  // The worker keeps the code to itself; pages get only the offer until it is clicked.
  if(msg?.type==="email:read")reply({offer:code.id,expires:code.expires,code:code.value});
  if(msg?.type==="email:redeem" && msg.offer===code.id){reply({code:code.value,expires:code.expires});code=undefined;}
  return false;
});
el("copy").onclick=()=>navigator.clipboard.writeText(el("alias").textContent).then(()=>{el("copy").textContent="Copied";},()=>status("Select the alias to copy it."));
el("change-inbox").onclick=()=>{window.setupAutofill.clear();step("send");status("");el("test-email").focus();};
el("finish").onclick=()=>{step("send");status("");el("test-email").focus();};
el("test-back").onclick=()=>{window.setupAutofill.clear();step("email");status("");};
el("test-form").onsubmit=async event=>{
  event.preventDefault();
  const connection=listener;
  if(!connection || connection.signal.aborted)return;
  el("test-send").disabled=true;el("test-send").setAttribute("aria-busy","true");
  earlySuggestion=undefined;
  window.setupAutofill.clear();
  el("test-code").value="";
  renderDigits();
  const recipient=el("test-email").value.trim();
  el("test-email").disabled=el("test-back").disabled=true;
  status("Sending test code…");
  try {
    const response=await fetch(receiver+"/v1/setup/test",{method:"POST",credentials:"omit",redirect:"error",
      signal:connection.signal,headers:{Authorization:"Bearer "+account.token,"Content-Type":"application/json"},
      body:JSON.stringify({email:recipient})});
    if(connection.signal.aborted)return;
    if(response.status===202){
      step("verify");el("sent-to").textContent=recipient;sample.focus();
      const outlook=/@(outlook|hotmail|live|msn)\.[a-z.]+$/i.test(recipient);
      status(outlook
        ? "Waiting for Outlook to forward the code. If it’s in Junk, mark it as Not junk, add autofill-test@papamo.dev to Safe senders, then send a fresh code."
        : "Waiting for the forwarded code. Check your forwarding settings if it doesn’t arrive.");
      earlySuggestion?.();
    }
    else if(response.status===429)status("Send limit reached. Try again later.");
    else if(response.status===400)status("Enter the inbox address that forwards to your alias.");
    else status("Could not send the test email. Try again.");
  } catch {if(!connection.signal.aborted)status("Could not send the test email. Try again.");}
  finally {if(!connection.signal.aborted){earlySuggestion=undefined;el("test-send").disabled=el("test-email").disabled=el("test-back").disabled=false;el("test-send").removeAttribute("aria-busy");}}
};
el("manage").onclick=()=>{void listen(true);};
el("skip-inbox").onclick=()=>{
  if(!hasVerifiedEmail())return;
  addingInbox=false;
  clearConfirmation();
  step("done");
  el("manage").focus();
};
el("retry").onclick=()=>{void listen(addingInbox);};
el("logout").onclick=async()=>{clearAccount();await api.storage.session.remove(["autofillAccount","pair","signin"]);status("Disconnected from this browser.");};
window.addEventListener("pagehide",stop);
api.storage.session.get("autofillAccount").then(({autofillAccount})=>adopt(autofillAccount));

for (const id of ["login","sms-connect"]) loadingButton(id);
