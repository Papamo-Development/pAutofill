const api=globalThis.browser??chrome;
const el=id=>document.getElementById(id);
const status=text=>{el("status").textContent=text;};
const site="https://www.papamo.dev", receiver="https://autofill.papamo.dev";
let account, exchanging=false, listener, code, codeTimer, linkTimer, expiredTimer;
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
// The account's connected inboxes as the receiver lists them: {email,address,verified}.
let inboxes=[], current=null;
const outlookInbox=/@(outlook|hotmail|live|msn)\.[a-z.]+$/i;
const inboxKey = email => "verifiedInbox:" + account.subject + ":" + email;
// Verified inboxes are also noted in this browser, which the popup reads. "own" is an inbox with
// a connector address; "1" is from before those, when every inbox forwarded to the one alias.
function notedInboxes(mark) {
  if (!account) return [];
  const prefix = inboxKey("");
  return Object.keys(localStorage).filter(key => key.startsWith(prefix) && (!mark || localStorage.getItem(key) === mark))
    .map(key => key.slice(prefix.length)).sort();
}
function noteInboxes() {
  for (const email of notedInboxes("own")) if (!inboxes.some(inbox => inbox.email === email && inbox.verified)) localStorage.removeItem(inboxKey(email));
  for (const inbox of inboxes) if (inbox.verified) localStorage.setItem(inboxKey(inbox.email), "own");
}
function hasVerifiedEmail() {
  return !!account && (localStorage.getItem("emailVerifiedFor") === account.subject || notedInboxes().length > 0);
}
function request(path, body, method="POST", signal=listener?.signal) {
  return fetch(receiver+path,{method,headers:{Authorization:"Bearer "+account.token,"Content-Type":"application/json"},
    ...(body ? {body:JSON.stringify(body)} : {}),credentials:"omit",cache:"no-store",redirect:"error",signal});
}
// A connector address on one line: the long random part is cut short, the domain stays. The
// element still holds the whole address, for copying and on hover.
function showAddress(element, address) {
  const at=address.lastIndexOf("@"), name=document.createElement("span"), domain=document.createElement("span");
  name.textContent=address.slice(0,at); domain.textContent=address.slice(at);
  element.classList.add("one-line");
  element.title=address;
  element.replaceChildren(name,domain);
}
function choose(inbox) {
  current=inbox;
  el("inbox-form").hidden=!!inbox;
  el("inbox-route").hidden=!inbox;
  el("email-intro").hidden=!!inbox;
  // Only the steps for this inbox's provider, or both when it isn't known.
  const gmail=/@(gmail|googlemail)\.com$/.test(inbox?.email), outlook=outlookInbox.test(inbox?.email);
  el("gmail").hidden=outlook; el("gmail").open=gmail;
  el("outlook").hidden=gmail; el("outlook").open=outlook;
  if(inbox) showAddress(el("alias"),inbox.address); else el("alias").textContent="";
  for (const id of ["route-email","test-email"]) el(id).textContent=el(id).title=inbox?.email ?? "";
  el("copy").textContent="Copy";
  el("copy").disabled=el("finish").disabled=!inbox || !listener;
}
async function addInbox(email) {
  const connection=listener;
  if (!connection || connection.signal.aborted) return;
  el("inbox-add").disabled=true;
  try {
    const response=await request("/v1/inboxes",{email});
    if (response.status===400) { status("Enter an email address you receive codes on."); return; }
    if (response.status===422) { status("You’ve connected the most inboxes an account can have. Remove one first."); return; }
    if (!response.ok) throw Error();
    const inbox=await response.json();
    if (connection.signal.aborted) return;
    inboxes=[...inboxes.filter(other=>other.email!==inbox.email),inbox].sort((a,b)=>a.email<b.email?-1:1);
    el("inbox-email").value="";
    choose(inbox); step("email"); status("");
    el("copy").focus();
  } catch { if (!connection.signal.aborted) status("Could not connect this email. Try again."); }
  finally { if (!connection.signal.aborted) el("inbox-add").disabled=false; }
}
async function removeInbox(email, own, name) {
  if (!window.confirm(own
    ? "Remove "+email+"? Its connector address stops working for good. Turn off forwarding in your email provider too."
    : "Remove "+email+" from this browser? Your email provider’s forwarding settings will stay in place.")) return;
  if (own) {
    try {
      const response=await request("/v1/inboxes",{email},"DELETE");
      if (!response.ok && response.status!==404) throw Error();
    } catch { status("Could not remove "+email+". Try again."); return; }
    inboxes=inboxes.filter(inbox=>inbox.email!==email);
  }
  localStorage.removeItem(inboxKey(email));
  if (current?.email===email) choose(null);
  if (!inboxes.length && !notedInboxes().length) {
    if (localStorage.getItem("emailVerifiedFor")===account.subject) localStorage.removeItem("emailVerifiedFor");
    void listen(true);
    return;
  }
  step(name);
  status("Removed "+email+".");
  (el(name)?.querySelector(".inboxes button") ?? el("manage")).focus();
}
function inboxRow({email,address,verified}, name) {
  const row=document.createElement("li"), text=document.createElement("div");
  const label=document.createElement("strong"), detail=document.createElement("small");
  label.textContent=label.title=email;
  if(address) showAddress(detail,address); else detail.textContent="Old shared address";
  text.append(label,detail);
  row.append(text);
  const action=(title,run)=>{
    const button=document.createElement("button");
    button.type="button"; button.textContent=title;
    button.setAttribute("aria-label",title+" for "+email);
    button.onclick=()=>run(button);
    row.append(button);
  };
  if (!address) action("Upgrade",()=>{ choose(null); step("email"); void addInbox(email); });
  else if (!verified) action("Finish setup",()=>{ choose({email,address,verified}); step("email"); status(""); });
  else action("Copy",button=>navigator.clipboard.writeText(address).then(()=>{button.textContent="Copied";},()=>status("Select the address to copy it.")));
  const remove=document.createElement("button");
  remove.type="button";
  remove.className="remove-inbox";
  remove.textContent="−";
  remove.setAttribute("aria-label","Remove "+email);
  remove.onclick=()=>void removeInbox(email,!!address,name);
  row.append(remove);
  return row;
}
function step(name) {
  if (name === "email" || name === "done") {
    const rows=[...inboxes, ...notedInboxes("1").filter(email => !inboxes.some(inbox => inbox.email === email)).map(email => ({email}))];
    const shown=name === "email" ? rows.filter(inbox => inbox.email !== current?.email) : rows;
    el(name === "email" ? "email-inboxes" : "verified-inboxes").replaceChildren(...shown.map(inbox => inboxRow(inbox,name)));
    if (name === "email") el("email-inboxes").hidden = !shown.length;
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
  el("test-send").disabled=el("test-back").disabled=false;el("test-send").removeAttribute("aria-busy");
  el("gmail-state").textContent="Reconnect to get Google’s confirmation.";
  el("copy").textContent="Copy";
  listener?.abort(); listener=undefined; code=undefined;
  clearTimeout(codeTimer);clearConfirmation();
  el("copy").disabled=el("finish").disabled=el("inbox-add").disabled=true;
}
function clearAccount() {
  stop();clearTimeout(expiredTimer);account=undefined;inboxes=[];choose(null);step("signin");
}
async function advance(autoConnect=false) {
  if (!account || account.expires<=Date.now()) {clearAccount();return;}
  const {pair}=await api.storage.session.get("pair");
  if(pair?.server!=="https://na.sms.papamo.dev/free/v1" || pair.subject!==account.subject) {
    step("sms");
    const access={origins:[site+"/*","https://na.sms.papamo.dev/*"]};
    if(autoConnect && await api.permissions.contains(access)){
      status("Checking your pSMS inbox…");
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
el("login-form").onsubmit=async event=>{
  event.preventDefault();
  if(exchanging)return;
  exchanging=true;el("login").disabled=true;
  try{
    if(!await api.permissions.request({origins:[site+"/*",receiver+"/*","https://na.sms.papamo.dev/*"]}))return;
    status("Signing in…");
    const grant=await pautofillLock.signIn(el("login-username").value,el("login-password").value,el("login-words").value);
    el("login-password").value=el("login-words").value="";
    el("signin-intro").textContent="Use the account you use for pSMS.";
    status("");await adopt(grant);
  }catch(error){status(error.message);}
  finally{exchanging=false;el("login").disabled=false;}
};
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
async function listen(addInbox=false){
  addingInbox=addInbox;
  stop();step(addInbox!==true && hasVerifiedEmail() ? "done" : "email");el("retry").hidden=true;status("Connecting your email…");
  const controller=listener=new AbortController();
  const post=(path,body)=>request(path,{scope:"account",...body},"POST",controller.signal);
  try {
    const pair=await crypto.subtle.generateKey({name:"RSA-OAEP",modulusLength:2048,publicExponent:new Uint8Array([1,0,1]),hash:"SHA-256"},false,["wrapKey","unwrapKey"]);
    const publicKey=btoa(String.fromCharCode(...new Uint8Array(await crypto.subtle.exportKey("spki",pair.publicKey))));
    const a=await post("/v1/aliases",{});if(!a.ok)throw Error();
    const {address}=await a.json();if(controller.signal.aborted)return;
    localStorage.setItem("emailAlias:"+account.subject,address);
    const list=await request("/v1/inboxes",undefined,"GET",controller.signal);
    if(!list.ok)throw Error();
    const found=(await list.json()).inboxes;if(controller.signal.aborted)return;
    inboxes=found;noteInboxes();
    current=inboxes.find(inbox=>inbox.email===current?.email) ?? null;
    const stream=await post("/v1/listen",{publicKey,onboarding:addInbox===true || !hasVerifiedEmail()});
    if(!stream.ok)throw Error();if(controller.signal.aborted)return;
    el("gmail-state").textContent="Google’s confirmation appears here.";
    choose(current);el("inbox-add").disabled=false;step(addInbox!==true && hasVerifiedEmail()?"done":"email");status("Listening for email.");
    const reader=stream.body.pipeThrough(new TextDecoderStream()).getReader();let buffer="";
    while(true){
      const {done,value}=await reader.read();if(done)break;buffer+=value;
      let i;
      while((i=buffer.indexOf("\n"))>=0){
        const line=buffer.slice(0,i);buffer=buffer.slice(i+1);if(!line)continue;
        const event=await decryptEmailEvent(line,pair.privateKey);
        const ttl=Math.min(300000,event.expires-Date.now());if(controller.signal.aborted||!(ttl>0))continue;
        if(event.kind==="setup-code" && (!el("verify").hidden || (!el("send").hidden && el("test-send").disabled)) && /^\d{6}$/.test(event.value) && /^[a-f0-9]{48}$/.test(event.proof)){
          void recentCodes.add([{owner:"account:"+account.subject,source:"Email",label:event.sender??"pAutofill test",inbox:event.inbox,code:event.value,expires:event.expires}]).catch(()=>{});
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
                if(typeof email==="string"){inboxes=inboxes.map(inbox=>inbox.email===email?{...inbox,verified:true}:inbox);noteInboxes();}
              }
              el("test-code").value="";
              localStorage.setItem("emailVerifiedFor",account.subject);
              addingInbox=false;clearConfirmation();choose(null);step("done");status("Email autofill verified.");
            } catch {if(!controller.signal.aborted)status("Verification failed. Send a new test code.");}
          });
          renderDigits();
          };
          if(el("verify").hidden)earlySuggestion=offer;else offer();
        }else if(event.kind==="otp"&&/^(?=[A-Za-z]*\d)[A-Za-z0-9]{4,8}$/.test(event.value)){
          void recentCodes.add([{owner:"account:"+account.subject,source:"Email",label:event.sender??"",inbox:event.inbox,code:event.value,expires:event.expires}]).catch(()=>{});
          clearTimeout(codeTimer);code={id:crypto.randomUUID(),value:event.value,expires:event.expires,inbox:event.inbox};
          codeTimer=setTimeout(()=>{code=undefined;},ttl);
          api.runtime.sendMessage({type:"email:arrival"}).catch(()=>{});status(event.inbox ? "Code received from "+event.inbox+"." : "Email code received.");
        }else if(event.kind==="gmail-confirmation"&&el("done").hidden&&/^https:\/\/(mail-settings|mail)\.google\.com\/mail\/vf-(?:[A-Za-z0-9_=-]+|(?:%5B|\[)[A-Za-z0-9_=-]+(?:%5D|\])-[A-Za-z0-9_=-]+)$/.test(event.value)){
          el("gmail-state").textContent="Google’s confirmation is ready.";
          const inbox=inboxes.find(inbox=>inbox.email===event.inbox);
          if(inbox)choose(inbox);
          el("confirm-for").hidden=!event.inbox;el("confirm-inbox").textContent=event.inbox ?? "";
          step("email");el("gmail").hidden=false;el("gmail").open=true;el("confirm").href=event.value;el("confirm").hidden=false;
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
  if(!sender.tab && sender.id===api.runtime.id && msg?.type==="setup:sms-mismatch")status("The inbox belongs to a different account. Sign in to pSMS with the same Papamo account and retry.");
  if(sender.tab || sender.id!==api.runtime.id || !code || code.expires<=Date.now())return false;
  // The worker keeps the code to itself; pages get only the offer until it is clicked.
  if(msg?.type==="email:read")reply({offer:code.id,expires:code.expires,code:code.value,inbox:code.inbox});
  if(msg?.type==="email:redeem" && msg.offer===code.id){reply({code:code.value,expires:code.expires});code=undefined;}
  return false;
});
el("copy").onclick=()=>navigator.clipboard.writeText(el("alias").textContent).then(()=>{el("copy").textContent="Copied";},()=>status("Select the address to copy it."));
el("inbox-form").onsubmit=event=>{event.preventDefault();void addInbox(el("inbox-email").value.trim());};
el("other-inbox").onclick=()=>{clearConfirmation();choose(null);step("email");status("");el("inbox-email").focus();};
el("change-inbox").onclick=()=>{window.setupAutofill.clear();step("send");status("");el("test-send").focus();};
el("finish").onclick=()=>{step("send");status("");el("test-send").focus();};
el("test-back").onclick=()=>{window.setupAutofill.clear();step("email");status("");};
el("test-form").onsubmit=async event=>{
  event.preventDefault();
  const connection=listener;
  if(!connection || connection.signal.aborted || !current)return;
  el("test-send").disabled=true;el("test-send").setAttribute("aria-busy","true");
  earlySuggestion=undefined;
  window.setupAutofill.clear();
  el("test-code").value="";
  renderDigits();
  const recipient=current.email;
  el("test-back").disabled=true;
  status("Sending test code…");
  try {
    // A server that doesn't answer leaves the page spinning; give up after 20 seconds.
    const response=await request("/v1/setup/test",{email:recipient,inbox:true},"POST",AbortSignal.any([connection.signal,AbortSignal.timeout(20000)]));
    if(connection.signal.aborted)return;
    if(response.status===202){
      step("verify");el("sent-to").textContent=recipient;sample.focus();
      status(outlookInbox.test(recipient)
        ? "Waiting for Outlook to forward the code. If it’s in Junk, mark it as Not junk, add autofill-test@papamo.dev to Safe senders, then send a fresh code."
        : "Waiting for the forwarded code. Check your forwarding settings if it doesn’t arrive.");
      earlySuggestion?.();
    }
    else if(response.status===429)status("Send limit reached. Try again later.");
    else if(response.status===404)status("This inbox was removed on another device. Add it again.");
    else status("Could not send the test email. Try again.");
  } catch (error) {if(!connection.signal.aborted)status(error?.name==="TimeoutError"?"The pAutofill email server didn't answer. Try again in a minute.":"Could not send the test email. Try again.");}
  finally {if(!connection.signal.aborted){earlySuggestion=undefined;el("test-send").disabled=el("test-back").disabled=false;el("test-send").removeAttribute("aria-busy");}}
};
el("manage").onclick=()=>{current=null;void listen(true);};
el("skip-inbox").onclick=()=>{
  if(!hasVerifiedEmail())return;
  addingInbox=false;
  clearConfirmation();
  choose(null);
  step("done");
  el("manage").focus();
};
el("retry").onclick=()=>{void listen(addingInbox);};
el("logout").onclick=async()=>{clearAccount();await api.storage.session.remove(["autofillAccount","pair","signin"]);await pautofillLock.forget();status("Disconnected from this browser.");};
window.addEventListener("pagehide",stop);
// Locked, signed out or waiting for the recovery kit: the lock page first, then back here.
(async()=>{
  if(await pautofillLock.page()){location.replace("lock.html?next=setup.html");return;}
  const {autofillAccount}=await api.storage.session.get("autofillAccount");
  await adopt(autofillAccount);
})();

for (const id of ["login","sms-connect"]) loadingButton(id);
