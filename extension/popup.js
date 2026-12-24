// Locked, signed out, or waiting for the recovery kit: show that page instead. The toolbar
// normally opens it directly; this covers the moment before it switches over. With ?self=1 the
// popup shows only the form for a self-hosted pVault, reached from the sign-in page.
const alone=new URLSearchParams(location.search).has("self");
if(alone)document.body.classList.add("alone");
async function leave(){
  const page=await pautofillLock.page();
  if(page && !(alone && page==="sign-in"))location.replace("lock.html");
  else if(alone && !page)location.replace("popup.html");
}
void leave().then(()=>pautofillLock.touch());
(globalThis.browser??chrome).storage.onChanged.addListener((changes,area)=>{
  if(area==="session" && ["locked","pair","autofillAccount","smsGrant"].some(key=>key in changes))void leave();
});
document.addEventListener("pointerdown",()=>void pautofillLock.touch(),{capture:true});
document.addEventListener("keydown",()=>void pautofillLock.touch(),{capture:true});
const api=globalThis.browser??chrome;
const el=id=>document.getElementById(id);
const local="http://127.0.0.1:47832";
function status(text){el("status").textContent=text}
const plans="https://www.papamo.dev/sms#plans";
// Shows a message, with "upgrade your plan" in the Free limit message as a link to the plans.
function say(element,text){
  const phrase="upgrade your plan", start=text.indexOf(phrase);
  if(start<0){element.textContent=text;return;}
  const link=document.createElement("a");
  link.href=plans;link.target="_blank";link.rel="noreferrer";link.className="plus-link";
  const svg="http://www.w3.org/2000/svg", icon=document.createElementNS(svg,"svg"), use=document.createElementNS(svg,"use");
  icon.setAttribute("class","icon");icon.setAttribute("aria-hidden","true");
  use.setAttribute("href","popup-icons.svg#external-link");icon.append(use);
  link.append(phrase,icon);
  // The link and the full stop after it stay on one line.
  const tail=text.slice(start+phrase.length), keep=document.createElement("span");
  keep.style.whiteSpace="nowrap";keep.append(link,tail);
  element.replaceChildren(text.slice(0,start),keep);
}
const hosted="https://na.sms.papamo.dev/free/v1";
let customServer=local+"/v1";
let custom=false, popupAccount, tabChosen=false;
// Two states: connected (turn sites off, disconnect), or not (one Sign in button). A self-hosted
// archive is a link away.
function show(pair){
  const connected=!!pair;
  el("signed-out").hidden=connected||custom;
  el("custom").hidden=connected||!custom;
  const verified=popupAccount && pair?.subject===popupAccount.subject && (localStorage.getItem("emailVerifiedFor")===popupAccount.subject || Object.keys(localStorage).some(key=>key.startsWith("verifiedInbox:"+popupAccount.subject+":")));
  // A self-hosted pVault with no Papamo account keeps and syncs authenticators of its own.
  const selfHosted=!popupAccount && !!pair?.token && !pair.subject;
  el("copy-alias").hidden=!popupAccount;el("export-auth").hidden=!popupAccount && !selfHosted;
  el("email-section").hidden=!!verified || (custom&&!connected);
  el("manage-inboxes").hidden=!verified;
  el("account-logout").hidden=!connected;
  if(!tabChosen) selectPane(connected?"codes":"settings");
  void showPlusOffer();
  el("signed-in").hidden=!connected;
  el("site").hidden=!tabOrigin() && everywhere;
  // Back from the self-hosted form to the two choices.
  el("mode").hidden=connected||!custom;
  if(connected)el("who").textContent=pair.username||(pair.server===hosted?"your Papamo account":new URL(pair.server).host);
  el("server").value=customServer;
}
el("mode").onclick=()=>{if(alone){location.replace("lock.html");return}custom=false;status("");show(null)};
el("self").onclick=()=>{custom=true;status("Enter the address and Browser autofill token from pSMS Settings, and your recovery words.");show(null)};
let currentTab;
let blockedSites=[];
let everywhere=false;
// In a tab opened to choose files on Firefox (see `chooseFiles`), the site is the page the popup
// was opened over.
const tabOrigin=()=>{
  const passed=new URLSearchParams(location.search).get("site");
  if(passed?.startsWith("https://"))return new URL(passed).origin;
  return currentTab?.url?.startsWith("https://")?new URL(currentTab.url).origin:"";
};
// Autofill is on for every site unless you turn it off here: a switch for the site in the tab,
// or for autofill itself until the browser lets it run on sites.
function showSite(){
  const origin=tabOrigin();
  const on=everywhere && !!origin && !blockedSites.includes(origin);
  el("site").hidden=everywhere && !origin;
  el("enable").setAttribute("aria-checked",String(on));
  el("enable-label").textContent=everywhere?"Autofill on this site":"Autofill on websites";
  el("enable-site").textContent=everywhere?new URL(origin).host:"Needs access to the sites you visit";
}
// Papamo Plus is offered on the Free plan only, and a dismissed offer stays away for a week.
const plusPause=7*24*60*60*1000;
async function showPlusOffer(){
  const {plusDismissed=0}=await api.storage.local.get("plusDismissed");
  el("plus-offer").hidden=!popupAccount || popupAccount.plus===true || Date.now()-plusDismissed<plusPause;
}
el("plus-dismiss").onclick=async()=>{
  await api.storage.local.set({plusDismissed:Date.now()});
  el("plus-offer").hidden=true;
};
async function detect(){
  const {server,blockedSites:blocked=[]}=await api.storage.local.get(["server","blockedSites"]);
  blockedSites=blocked;
  if(server && server!==hosted){customServer=server;custom=true}
  if(alone)custom=true;
  const [tab]=await api.tabs.query({active:true,currentWindow:true});
  currentTab=tab;
  // Firefox asks for site access separately from installing.
  everywhere=await api.permissions.contains({origins:["https://*/*"]});
  showSite();
  const {pair,autofillAccount}=await api.storage.session.get(["pair","autofillAccount"]);
  popupAccount=autofillAccount?.expires>Date.now()?autofillAccount:null;
  show(pair);
  if(pair){status(everywhere?"":"Turn on autofill to fill codes on sign-in pages.");return}
  // pVault running on this computer: the quickest way in, approved in the app.
  try{
    const r=await fetch(local+"/.well-known/psms",{redirect:"error",signal:AbortSignal.timeout(1200)});
    if((await r.json()).service==="psms")el("here").hidden=false;
  }catch{}
  const {localAsk}=await api.storage.session.get("localAsk");
  status(localAsk?.state==="waiting"?"Waiting for you to click Allow in pSMS…":"");
}
const customKey=input=>pautofillLock.recoveryKey(input);
el("connect").onclick=async()=>{
  try{
    const u=new URL(el("server").value);
    if(u.username||u.password||u.search||u.hash||!(u.protocol==="https:" || (u.protocol==="http:" && u.hostname==="127.0.0.1")))throw Error();
    if(!await api.permissions.request({origins:[u.protocol+"//"+u.hostname+"/*"]}))return;
    const key=await customKey(el("key").value),token=el("token").value.trim();
    if(!key || !/^[a-f\d]{64}$/i.test(token)){status("Enter your recovery words or original key and a browser autofill token.");return}
    const server=u.href.replace(/\/+$/,"");
    const r=await fetch(server+"/otp/recent",{headers:{Authorization:"Bearer "+token},redirect:"error",credentials:"omit",cache:"no-store",signal:AbortSignal.timeout(5000)});
    if(!r.ok){status("Connection denied. Check the server and the Browser autofill token.");return}
    await api.storage.local.set({server});await api.storage.session.set({pair:{key,token,server}});
    el("key").value=el("token").value="";show({server});status("Connected.");
  }catch{status("Could not connect. Check the server address and try again.")}
};
el("enable").onclick=async()=>{
  try{
    if(!everywhere){
      if(!await api.permissions.request({origins:["https://*/*"]}))return;
      everywhere=true;showSite();status("Autofill enabled.");return
    }
    const origin=tabOrigin();
    if(!origin)return;
    const off=!blockedSites.includes(origin);
    blockedSites=blockedSites.filter(s=>s!==origin);
    if(off)blockedSites.push(origin);
    await api.storage.local.set({blockedSites});
    if(off)await api.tabs.sendMessage(currentTab.id,{type:"site:disabled"}).catch(()=>{});
    showSite();
    status(off?"Off on this site.":"On for this site again.");
  }catch{status("Could not change this site. Try again.")}
};
el("mode").disabled=el("server").disabled=el("connect").disabled=el("enable").disabled=true;
detect().catch(()=>status("Open Settings in pSMS to connect.")).finally(()=>{
  el("mode").disabled=el("server").disabled=el("connect").disabled=el("enable").disabled=false;
});

el("local").onclick=async()=>{
  try{
    // The app may hand over a papamo.dev inbox, so ask for it now while there's a click.
    await api.permissions.request({origins:["https://na.sms.papamo.dev/*"]}).catch(()=>false);
    if(!await api.runtime.sendMessage({type:"psms:local-connect"}))throw Error();
    status("Click Allow in pSMS to finish.");
  }catch{status("Could not reach pSMS on this computer. Open it and try again.")}
};
// Connected (or refused) while the popup is open: show it straight away.
api.storage.onChanged.addListener(async(changes,area)=>{
  if(area!=="session")return;
  if(changes.pair?.newValue){show(changes.pair.newValue);status("Connected.")}
  const ask=changes.localAsk?.newValue;
  if(ask?.state==="denied")status("pSMS didn't allow it. Choose Connect again to retry.");
  if(ask?.state==="expired")status("No answer from pSMS. Choose Connect again.");
});

el("email").onclick=async()=>{
  try {
    if (!await api.runtime.sendMessage({type:"ui:open-tab",url:api.runtime.getURL("setup.html")})) throw Error();
    window.close();
  } catch { status("Could not open setup. Try again."); }
};

async function smsHistoryOwner(pair) {
  const bytes=await crypto.subtle.digest("SHA-256",new TextEncoder().encode(pair.server+" "+pair.token));
  return "sms:"+Array.from(new Uint8Array(bytes),n=>n.toString(16).padStart(2,"0")).join("");
}

async function refreshSmsHistory() {
  const {pair}=await api.storage.session.get("pair");
  if (!pair?.key || !pair.token) return;
  const response=await fetch(pair.server+"/otp/recent",{headers:{Authorization:"Bearer "+pair.token},
    credentials:"omit",redirect:"error",cache:"no-store",signal:AbortSignal.timeout(4000)});
  if (!response.ok) throw Error();
  const owner=await smsHistoryOwner(pair);
  const key=await pautofillLock.messageKey(pair.key);
  const rows=[], sealed=await response.json();
  let opened=false;
  for (const row of sealed) {
    try {
      const bytes=Uint8Array.from(atob(row.body),c=>c.charCodeAt(0));
      const plaintext=await crypto.subtle.decrypt({name:"AES-GCM",iv:bytes.slice(0,12)},key,bytes.slice(12));
      opened=true;
      const message=JSON.parse(new TextDecoder().decode(plaintext));
      const host=/^@([a-z\d.-]+) #\d{4,8}$/i.exec(message.body.trimEnd().split(/\r?\n/).pop())?.[1]??"";
      const item=extractSuggestion(message,host,row.archived_at,Date.now(),true,recentCodes.retention);
      if (item) rows.push({owner,source:"SMS",label:host||item.sender,code:item.code,receivedAt:row.archived_at*1000,expires:item.expires});
    } catch { /* Ignore records encrypted with another inbox key. */ }
  }
  if ((await api.storage.session.get("pair")).pair?.token===pair.token) await recentCodes.add(rows);
  if (pair.unverified && sealed.length) await pautofillLock.settleKey(pair.token,opened);
}

function popupIcon(name) {
  const svg=document.createElementNS("http://www.w3.org/2000/svg","svg");
  const use=document.createElementNS(svg.namespaceURI,"use");
  use.setAttribute("href","popup-icons.svg#"+name);
  svg.setAttribute("class","icon");svg.setAttribute("aria-hidden","true");svg.append(use);
  return svg;
}
el("search-codes").oninput=()=>void renderRecent();
document.addEventListener("keydown", event=>{
  if(el("codes-pane").hidden || event.defaultPrevented || event.isComposing ||
     event.ctrlKey || event.metaKey || event.altKey) return;
  const target=document.activeElement;
  if(target?.matches("input,textarea,select") || target?.isContentEditable) return;
  if(event.key===" " && target?.closest("button,a[href]")) return;
  if([...event.key].length!==1 && event.key!=="Dead") return;
  // Move focus before the browser inserts the character, including a composed accent.
  el("search-codes").focus();
});
function totpClock(period, expires) {
  const clock=document.createElement("span");
  clock.className="source totp-clock";
  clock.setAttribute("role","img");
  const label="Code refreshes at "+new Date(expires).toLocaleTimeString();
  clock.title=label;
  clock.setAttribute("aria-label",label);
  clock.style.setProperty("--period",period+"s");
  clock.style.setProperty("--elapsed",Math.min(0,expires-period*1000-Date.now())+"ms");
  clock.append(popupIcon("shield-check"));
  return clock;
}
let renderGeneration=0, expiryTimer;
async function renderRecent() {
  const generation=++renderGeneration;
  const {pair,autofillAccount}=await api.storage.session.get(["pair","autofillAccount"]);
  const smsOwner=pair?.token ? await smsHistoryOwner(pair) : null;
  const owner=autofillAccount?.expires>Date.now() ? "account:"+autofillAccount.subject : null;
  const rows=(await recentCodes.list()).filter(row=>row.owner===owner || row.owner===smsOwner || row.owner.startsWith("receiver:"));
  const historyOwners=new Set(rows.map(row=>row.owner));
  const [active]=await api.tabs.query({active:true,currentWindow:true});
  const origin=active?.url?.startsWith("https://") ? new URL(active.url).origin : null;
  // When each authenticator row was last used on this site, if ever.
  let usedHere=()=>0;
  const {owner:keeper}=await authenticator.owner();
  if (keeper && origin) {
    const entries=await authenticator.list(keeper);
    // Linked to this site, used on it before, or named after it; the ones used here come first.
    const usage=await totpUsage.load(keeper);
    const named=namedAfterSite(origin);
    const linked=totpUsage.orderEntries(usage,origin,entries.filter(entry=>usedOn(usage,origin,entry) || named(entry)),
      entries.filter(entry=>entry.sites.includes(origin)).map(entry=>entry.id));
    const generated=await Promise.all(linked.map(async entry=>({
      ...await authenticator.generate(entry), entry, source:"Authenticator", label:entry.name
    })));
    rows.unshift(...generated);
    usedHere=entry=>usage[origin]?.[entry.id] ?? 0;
  }
  if (generation!==renderGeneration) return;
  const clear=el("clear-recent");
  clear.disabled=!historyOwners.size;
  clear.onclick=async()=>{
    try {
      await recentCodes.clear(historyOwners);
      await renderRecent();
      el("copy-status").textContent="History cleared.";
    } catch { el("copy-status").textContent="Could not clear history. Try again."; }
  };
  clearTimeout(expiryTimer);
  const list=el("recent-list");
  list.replaceChildren();
  const query=el("search-codes").value.trim().toLowerCase();
  const matches=rows.filter(row=>[row.label,row.inbox,row.source,row.code].join(" ").toLowerCase().includes(query));
  el("recent-empty").hidden=matches.length>0;
  el("recent-empty").textContent=query?"No matching codes.":"New codes will appear here.";
  // The same groups, in the same order, as the suggestion on a page and the desktop picker.
  // "Recent" is one list, newest first: a code by when it arrived, an entry by its last use here.
  const groupOf=row=>row.entry && !usedHere(row.entry) ? "totp" : "recent";
  const titles={recent:"Recent",totp:"Authenticator"};
  const when=row=>row.entry ? usedHere(row.entry) : row.receivedAt;
  const grouped=[...matches.filter(row=>groupOf(row)==="recent").sort((a,b)=>when(b)-when(a)),
    ...matches.filter(row=>groupOf(row)==="totp")];
  let lastGroup;
  for (const row of grouped) {
    if(groupOf(row)!==lastGroup){
      lastGroup=groupOf(row);
      const heading=document.createElement("li");
      heading.className="group"; heading.textContent=titles[lastGroup];
      list.append(heading);
    }
    const li=document.createElement("li"), info=document.createElement("div");
    const label=document.createElement("small"), value=document.createElement("strong"), copy=document.createElement("button");
    label.textContent=label.title=row.label || row.source;
    value.textContent=row.code;
    copy.append(popupIcon("copy"));copy.title="Copy code";
    copy.setAttribute("aria-label","Copy "+row.source+" code "+row.code);
    copy.onclick=async()=>{
      if (!row.entry && row.expires<=Date.now()) { await renderRecent();return; }
      try {
        let code=row.code;
        if(row.entry){
          const [tab]=await api.tabs.query({active:true,currentWindow:true});
          const here=tab?.url?.startsWith("https://") ? new URL(tab.url).origin : null;
          if(!here || await authOwner()!==row.entry.owner || !(usedOn(await totpUsage.load(row.entry.owner),here,row.entry) || namedAfterSite(here)(row.entry))){await renderRecent();return;}
          code=(await authenticator.generate(row.entry)).code;
          await totpUsage.record(row.entry.owner,here,row.entry.id);
        }
        await navigator.clipboard.writeText(code);copy.replaceChildren(popupIcon("check"));el("copy-status").textContent="Code copied."; }
      catch { el("copy-status").textContent="Select the code to copy it manually."; }
    };
    info.append(label,value);
    if(row.inbox){
      // Which connected inbox the email came to.
      const inbox=document.createElement("small");
      inbox.className="inbox"; inbox.textContent=inbox.title="To "+row.inbox;
      info.append(inbox);
    }
    if(!row.entry){
      const time=document.createElement("time"), received=new Date(row.receivedAt);
      time.dateTime=received.toISOString();
      time.textContent="Received "+received.toLocaleTimeString([], {hour:"numeric",minute:"2-digit",second:"2-digit"});
      if(row.expires<=Date.now()){copy.disabled=true;time.textContent+=" · Copy expired";}
      info.append(time);
    }
    if(row.entry && usedHere(row.entry)){
      // The same words as the desktop picker: when the entry was last used on this site.
      const minutes=Math.floor((Date.now()-usedHere(row.entry))/60000), time=document.createElement("time");
      time.dateTime=new Date(usedHere(row.entry)).toISOString();
      time.textContent="Used "+(minutes<1 ? "just now" : minutes<60 ? minutes+" min ago" : Math.floor(minutes/60)+" hr ago");
      info.append(time);
    }
    const badge=row.entry ? totpClock(row.entry.period,row.expires) : document.createElement("span");
    if(!row.entry){
      badge.className=row.source==="SMS"?"source sms":"source";
      badge.append(popupIcon(row.source==="SMS"?"message-square":"mail"));
    }
    li.append(badge,info,copy);list.append(li);
  }
  const now=Date.now();
  const deadlines=rows.map(row=>row.entry || row.expires>now ? row.expires : row.receivedAt+recentCodes.retention);
  if(deadlines.length) expiryTimer=setTimeout(renderRecent,Math.max(0,Math.min(...deadlines)-now));
}
api.storage.onChanged.addListener((changes,area)=>{
  if(area==="session" && (changes.recentCodes || changes.autofillAccount || changes.pair)) void renderRecent();
});
void renderRecent();
// The phone stopped sending texts to pSMS (health.js): say so above the codes.
async function showPhoneHealth(){
  const found=await phoneHealth.current();
  el("phone-health").hidden=!found;
  if(!found)return;
  el("health-title").textContent=found.title;
  el("health-detail").textContent=found.detail;
  el("health-guide").href=phoneHealth.guide;
  el("health-dismiss").onclick=()=>void phoneHealth.dismiss(found.kind);
}
api.storage.onChanged.addListener((changes,area)=>{
  if((area==="session" && (changes.phoneHealth || changes.pair)) || (area==="local" && changes.healthDismissed))void showPhoneHealth().catch(()=>{});
});
void showPhoneHealth().catch(()=>{});
void phoneHealth.refresh().catch(()=>{});
let refreshingSms=false;
async function pollSms() {
  if(refreshingSms)return;
  refreshingSms=true;
  try { await refreshSmsHistory(); } catch { el("recent-empty").textContent="Couldn’t refresh SMS codes."; }
  finally {refreshingSms=false;}
}
void pollSms();
setInterval(pollSms,5000);

function selectPane(name) {
  for(const key of ["codes","auth","settings"]) {
    const active=key===name, tab=el("tab-"+key);
    tab.setAttribute("aria-selected",String(active)); tab.tabIndex=active?0:-1;
    el(key+"-pane").hidden=!active;
  }
  if(name==="auth") void showAuthenticator();
  if(name==="codes") void renderRecent();
}
for(const [i,name] of ["codes","auth","settings"].entries()) {
  const tab=el("tab-"+name);
  tab.onclick=()=>{tabChosen=true;selectPane(name);};
  tab.onkeydown=event=>{
    const index={ArrowLeft:(i+2)%3,ArrowRight:(i+1)%3,Home:0,End:2}[event.key];
    if(index===undefined)return;
    event.preventDefault();
    const next=el("tab-"+["codes","auth","settings"][index]);next.focus();next.click();
  };
}
el("manage-inboxes").onclick=()=>el("email").click();
el("copy-alias").onclick=async()=>{
  const {autofillAccount: session}=await api.storage.session.get("autofillAccount");
  if(!session || session.expires<=Date.now()) return;
  const key="emailAlias:"+session.subject;
  try {
    let address=localStorage.getItem(key);
    if(!address){
      const response=await fetch("https://autofill.papamo.dev/v1/aliases",{
        method:"POST", credentials:"omit", redirect:"error", cache:"no-store",
        headers:{Authorization:"Bearer "+session.token,"Content-Type":"application/json"},
        body:JSON.stringify({scope:"account"})
      });
      if(!response.ok) throw Error();
      address=(await response.json()).address;
      if(typeof address!=="string" || !address.includes("@")) throw Error();
      localStorage.setItem(key,address);
    }
    await navigator.clipboard.writeText(address);
    status("Alias copied. To forward an inbox, use its own address in Manage inboxes.");
  } catch {status("Could not copy your alias. Try again.");}
};
loadingButton("copy-alias");
// Logging out forgets the account or server in this browser, so it asks first.
el("account-logout").onclick=()=>el("logout-dialog").showModal();
el("logout-dialog").addEventListener("close",async()=>{
  if(el("logout-dialog").returnValue!=="logout")return;
  await api.storage.session.remove(["autofillAccount","pair","signin","recentCodes"]);
  await pautofillLock.forget();
  popupAccount=null;show(null);selectPane("settings");status("Logged out.");
});
function siteEditor(values) {
  const group=document.createElement("fieldset"), legend=document.createElement("legend");
  legend.textContent="Linked sites";
  const rows=document.createElement("div"), add=document.createElement("button");
  group.className="site-editor";
  add.type="button";add.textContent="+ Add site";
  function append(value) {
    const row=document.createElement("div"), input=document.createElement("input"), remove=document.createElement("button");
    row.className="site-row";input.value=value;input.placeholder="example.com";
    input.setAttribute("aria-label","Site address");
    remove.type="button";remove.textContent="−";remove.setAttribute("aria-label","Remove site");
    remove.onclick=()=>{row.remove();add.focus();};
    row.append(input,remove);rows.append(row);
    return input;
  }
  values.forEach(append);
  add.onclick=()=>{
    const current=tabOrigin();
    const listed=current && Array.from(rows.querySelectorAll("input")).some(input=>{
      try { return authenticator.origin(input.value)===current; }
      catch { return false; } // Other rows may still be partially typed.
    });
    append(listed ? "" : current).focus();
  };
  group.append(legend,rows,add);
  return group;
}
function sitesFrom(group) {
  const values=Array.from(group.querySelectorAll("input"), input=>input.value.trim()).filter(Boolean);
  return [...new Set(values.map(authenticator.origin))];
}
function usedOn(usage,origin,entry) {
  return entry.sites.includes(origin) || !!usage[origin]?.[entry.id];
}
// The Papamo account, or "local" for a self-hosted pVault without one.
async function authOwner() {
  return (await authenticator.owner()).owner;
}
let authRender=0, authTimer;
function actionIcon(icon,label) {
  const button=document.createElement("button");
  button.type="button";button.title=label;button.setAttribute("aria-label",label);
  button.append(popupIcon(icon));return button;
}
const timing=el("auth-timing");
function updateTimingVisibility(){
  const text=el("auth-secret").value.trim();
  const manual=!found && /^[a-z2-7\s=]*$/i.test(text);
  timing.hidden=timing.disabled=!manual;
}
// Accounts read from a scanned QR code or chosen files, each listed with its own title before
// they are saved. The sources are parsed again on save, so the export choice applies to the keys.
let found=null, foundRun=0;
async function readSources(files,text){
  const inputs=[];
  for(const file of files){
    if(/\.1pux$/i.test(file.name)) inputs.push(await read1Password(file));
    else if(/\.(json|2fas|txt|csv)$/i.test(file.name)) inputs.push(await file.text());
    else inputs.push(await readQr(file));
  }
  if(text) inputs.push(text);
  return inputs;
}
async function parseSources(inputs,exportable){
  const entries=[], parts=[];
  let skipped=0;
  for(const input of inputs){
    const result=await importTotp(input,"Authenticator",exportable);
    entries.push(...result.entries); skipped+=result.skipped;
    if(result.total>1) parts.push(result.part+"/"+result.total);
  }
  return {entries,skipped,parts};
}
function showFound(){
  const box=el("auth-found"), list=el("auth-found-list"), note=el("auth-found-note");
  const count=found?.entries?.length || 0;
  list.replaceChildren();
  box.hidden=!found;
  el("auth-secret-label").hidden=el("auth-title-label").hidden=Boolean(found);
  el("auth-sites").hidden=count>1;
  note.hidden=count<2;
  updateTimingVisibility(); countAdded();
  if(!found) return;
  box.querySelector(".auth-found-head span").textContent=found.loading ? "Reading…" :
    (count===1 ? "1 account found" : count+" accounts found")+(found.skipped ? " · "+found.skipped+" skipped" : "")+
    (found.slots===undefined ? "" : " · "+(found.slots===1 ? "1 slot" : found.slots+" slots")+" left of "+found.limit);
  found.entries?.forEach((entry,index)=>{
    const row=document.createElement("li"), name=document.createElement("input");
    name.value=found.names[index]; name.maxLength=120; name.required=found.keep[index]; name.disabled=!found.keep[index];
    name.setAttribute("aria-label","Title for account "+(index+1));
    name.oninput=()=>{found.names[index]=name.value;};
    if(count>1){
      const keep=document.createElement("input");
      keep.type="checkbox"; keep.checked=found.keep[index];
      keep.setAttribute("aria-label","Add account "+(index+1));
      keep.onchange=()=>{found.keep[index]=keep.checked; name.disabled=!keep.checked; name.required=keep.checked; countAdded();};
      row.append(keep);
    }
    row.append(name); list.append(row);
  });
}
// The plan's free slots for this account, or nothing when it is not known.
async function freeSlots(){
  const owner=await authOwner();
  const {autofillAccount:account}=await api.storage.session.get("autofillAccount");
  if(!owner || account?.subject!==owner)return {};
  const limit=authenticator.itemLimit(account.plus);
  return {limit,slots:Math.max(0,limit-(await authenticator.list(owner)).length)};
}
function countAdded(){
  const chosen=found?.keep ? found.keep.filter(Boolean).length : 1;
  const button=el("auth-form").querySelector(".primary"), error=el("import-error");
  button.textContent=chosen===1 || chosen===0 ? "Add authenticator" : "Add "+chosen+" authenticators";
  const over=found?.slots!==undefined && (chosen>found.slots || found.slots===0);
  button.disabled=over || chosen===0;
  if(over)say(error,(found.slots ? "Choose up to "+found.slots+". " : "")+authenticator.limitMessage(found.limit));
  else if(found?.slots!==undefined)error.textContent="";
}
function clearFound(){
  foundRun++; found=null; el("qr").value="";
  showFound();
}
async function loadFound(files,text){
  const run=++foundRun, error=el("import-error");
  error.textContent="";
  found={loading:true}; showFound();
  try {
    if(files.reduce((n,file)=>n+file.size,0)>32*1024*1024 || files.some(file=>file.size>8*1024*1024))
      throw new AuthenticatorInputError("Use files under 8 MB each and 32 MB total.");
    const inputs=await readSources(files,text);
    const result=await parseSources(inputs,false);
    if(run!==foundRun) return;
    if(!result.entries.length) throw new AuthenticatorInputError("No supported time-based accounts found.");
    const room=await freeSlots();
    if(run!==foundRun) return;
    // Tick as many as fit; the rest can be swapped in by hand.
    found={inputs,...result,...room,names:result.entries.map(entry=>entry.name.replace(/:\s*/,": ")),
      keep:result.entries.map((_,index)=>room.slots===undefined || index<room.slots)};
    showFound();
    el("auth-found-list").querySelector("input:not([type=checkbox])")?.focus();
  } catch(cause) {
    if(run!==foundRun) return;
    // Nothing to add: go back to the list and say why there.
    await showAuthenticator();
    say(el("auth-status"),cause instanceof AuthenticatorInputError ? cause.message :
      files.length ? "Could not read the selected file. Choose a valid QR image or decrypted backup." : "This QR code has invalid or unsupported data.");
  }
}
el("qr").addEventListener("change",()=>{
  const files=Array.from(el("qr").files);
  if(!files.length) return;
  openAuthForm();
  void loadFound(files,"");
});
function resetAuthForm(){
  el("auth-form").reset(); clearFound();
  el("auth-sites").replaceChildren(); updateTimingVisibility();
}
let suggestedTitle="";
el("auth-secret").addEventListener("input",()=>{
  updateTimingVisibility();
  const title=el("auth-title");
  let label="";
  try {
    const link=new URL(el("auth-secret").value.trim());
    if(link.protocol==="otpauth:" && link.host==="totp") {
      label=decodeURIComponent(link.pathname.slice(1)).trim().replace(/:\s*/,": ").slice(0,title.maxLength);
    }
  } catch { /* A partial link has no title yet. */ }
  if(!title.value || title.value===suggestedTitle) title.value=label;
  suggestedTitle=label;
});
function openAuthForm(){
  closeAuthMenu();
  resetAuthForm();
  el("import-error").textContent="";
  authRender++;clearTimeout(authTimer);el("auth-list").hidden=true;el("auth-form").hidden=false;
  el("auth-add").hidden=true;el("auth-status").textContent="";
  if(!el("auth-sites").children.length) el("auth-sites").append(siteEditor([tabOrigin()]));
}
// The + button opens a menu: create from a setup key, import QR images or backups, or scan the tab.
const authMenu=el("auth-menu"), authMenuItems=()=>Array.from(authMenu.querySelectorAll('[role="menuitem"]'));
function openAuthMenu(focusLast=false){
  authMenu.hidden=false; el("auth-add").setAttribute("aria-expanded","true");
  const items=authMenuItems(); items[focusLast ? items.length-1 : 0].focus();
}
function closeAuthMenu(refocus=false){
  if(authMenu.hidden) return;
  authMenu.hidden=true; el("auth-add").setAttribute("aria-expanded","false");
  if(refocus) el("auth-add").focus();
}
el("auth-add").onclick=()=>{ if(authMenu.hidden) openAuthMenu(); else closeAuthMenu(); };
el("auth-add").addEventListener("keydown",event=>{
  if(event.key==="ArrowDown" || event.key==="ArrowUp"){ event.preventDefault(); openAuthMenu(event.key==="ArrowUp"); }
});
authMenu.addEventListener("keydown",event=>{
  const items=authMenuItems(), index=items.indexOf(document.activeElement);
  const move={ArrowDown:1,ArrowUp:-1}[event.key];
  if(move){ event.preventDefault(); items[(index+move+items.length)%items.length].focus(); }
  else if(event.key==="Home" || event.key==="End"){ event.preventDefault(); items[event.key==="Home" ? 0 : items.length-1].focus(); }
  else if(event.key==="Escape"){ event.preventDefault(); closeAuthMenu(true); }
  else if(event.key==="Tab") closeAuthMenu();
});
document.addEventListener("pointerdown",event=>{ if(!event.target.closest?.(".auth-menu-anchor")) closeAuthMenu(); });
el("auth-create").onclick=()=>{ openAuthForm(); el("auth-secret").focus(); };
// Firefox closes its toolbar popup when a file chooser opens, taking the chooser with it, so
// there the popup opens in a tab at the same button, to be pressed again.
async function chooseFiles(input, pick){
  const inPopup=api.extension?.getViews?.({type:"popup"})?.includes(window) ?? !location.search;
  if(typeof api.runtime.getBrowserInfo==="function" && inPopup){
    const url=new URL(api.runtime.getURL("popup.html"));
    url.searchParams.set("pick",pick);
    if(tabOrigin())url.searchParams.set("site",tabOrigin());
    await api.tabs.create({url:url.href});
    window.close();
    return;
  }
  el(input).value=""; el(input).click();
}
el("auth-import").onclick=()=>{ closeAuthMenu(); void chooseFiles("qr","import"); };
// The QR button beside the setup key: one account fills the field; a batch QR (a Google
// Authenticator export) adds every account at once, to be renamed or removed from the list.
el("auth-secret-qr").onclick=()=>void chooseFiles("auth-secret-file","qr");
// Opened in a tab by `chooseFiles`: the Authenticator tab, at the button that was pressed.
{
  const pick=new URLSearchParams(location.search).get("pick");
  if(pick){
    document.body.classList.add("in-tab");
    el("tab-auth").click();
    if(pick==="qr"){openAuthForm();el("auth-secret-qr").focus();}
    else void showAuthenticator().then(()=>{
      if(el("auth-add").hidden)return;
      el("auth-add").click();el("auth-import").focus();
    });
  }
}
el("auth-secret-file").addEventListener("change",async()=>{
  const [file]=el("auth-secret-file").files, button=el("auth-secret-qr"), error=el("import-error");
  if(!file || button.disabled) return;
  const generation=authRender;
  button.disabled=true; error.textContent="";
  let fallback="Could not read this image. Choose a clear image of the entire QR code.";
  try {
    if(file.size>8*1024*1024) throw new AuthenticatorInputError("Use an image under 8 MB.");
    const payload=await readQr(file);
    if(!/^otpauth:\/\/totp\/|^otpauth-migration:\/\/offline\?/i.test(payload))
      throw new AuthenticatorInputError("This QR code does not contain an authenticator setup link.");
    fallback="This QR code has invalid or unsupported data.";
    const exportable=true;
    const result=await importTotp(payload,"Authenticator",exportable);
    if(generation!==authRender) return;
    if(!result.entries.length) throw new AuthenticatorInputError("No supported time-based accounts found.");
    if(result.entries.length===1){
      el("auth-secret").value=payload; el("auth-secret").dispatchEvent(new Event("input"));
      if(!el("auth-title").value) el("auth-title").value=result.entries[0].name.replace(/:\s*/,": ").slice(0,120);
      el("auth-title").focus();
      return;
    }
    const owner=await authOwner();
    if(!owner){ error.textContent="Sign in again to add an authenticator."; return; }
    if(generation!==authRender) return;
    fallback="Could not save to browser storage. Try again.";
    await authenticator.saveAll(result.entries.map(entry=>({...entry,owner,name:entry.name.replace(/:\s*/,": "),sites:[]})));
    queueSync();
    resetAuthForm();
    await showAuthenticator();
    el("auth-status").textContent=result.entries.length+" accounts added."+
      (result.total>1 ? " Transfer part "+result.part+"/"+result.total+"." : "")+
      (result.skipped ? " "+result.skipped+" skipped." : "")+" Use edit to rename, link sites or remove.";
  } catch(cause) {
    if(generation===authRender) error.textContent=cause instanceof AuthenticatorInputError ? cause.message : fallback;
  } finally { button.disabled=false; }
});
el("auth-cancel").onclick=()=>{resetAuthForm();void showAuthenticator();};
async function showAuthenticator() {
  const generation=++authRender;clearTimeout(authTimer);closeAuthMenu();
  const owner=await authOwner();
  if(generation!==authRender)return;
  const list=el("auth-list");list.replaceChildren();list.hidden=false;
  el("auth-form").hidden=true;el("auth-add").hidden=!owner;
  say(el("auth-status"),owner?syncProblem:"Sign in with Papamo, or connect your own pSMS server, to add authenticators.");
  if(!owner)return;
  const entries=await authenticator.list(owner);
  if(generation!==authRender)return;
  if(!entries.length){el("auth-status").textContent=syncProblem||"No authenticators yet.";return;}
  const codes=[];
  // Drop usage of removed entries, then list the ones used on this tab's site first.
  const origin=tabOrigin();
  const usage=await totpUsage.forget(owner,entries.map(entry=>entry.id)).catch(()=>({}));
  if(generation!==authRender)return;
  const ordered=origin ? totpUsage.orderEntries(usage,origin,entries,entries.filter(entry=>entry.sites.includes(origin)).map(entry=>entry.id))
    : totpUsage.orderEntries(usage,"",entries,[]);
  for(const entry of ordered) {
    const row=document.createElement("li"),info=document.createElement("div");
    const title=document.createElement("small"),value=document.createElement("strong");
    title.textContent=entry.name;info.append(title,value);codes.push({entry,value,row});
    const copy=actionIcon("copy","Copy code for "+entry.name), edit=actionIcon("edit","Edit "+entry.name);
    copy.onclick=async()=>{try{
      if(await authOwner()!==owner)return;
      await navigator.clipboard.writeText((await authenticator.generate(entry)).code);
      if(origin)await totpUsage.record(owner,origin,entry.id).catch(()=>{});
      el("auth-status").textContent="Code copied.";
    }catch{el("auth-status").textContent="Could not copy code.";}};
    edit.onclick=()=>{
      ++authRender;clearTimeout(authTimer);list.replaceChildren();el("auth-add").hidden=true;
      const form=document.createElement("form"),name=document.createElement("input"),label=document.createElement("label");
      label.textContent="Title";name.value=entry.name;name.required=true;name.maxLength=120;label.append(name);
      const links=siteEditor(entry.sites),actions=document.createElement("div");
      actions.className="form-actions";
      for(const text of ["Save","Cancel","Remove"]){
        const button=document.createElement("button");button.textContent=text;button.type=text==="Save"?"submit":"button";
        if(text==="Cancel")button.onclick=showAuthenticator;
        if(text==="Remove")button.onclick=async()=>{if(await authOwner()===owner && confirm("Remove this authenticator?")){await authenticator.remove(entry.id);queueSync();await showAuthenticator();}};
        actions.append(button);
      }
      const settings=timing.cloneNode(true);
      settings.removeAttribute("id");
      settings.hidden=settings.disabled=false;
      const digits=settings.querySelector('[name="digits"]'),period=settings.querySelector('[name="period"]');
      digits.value=String(entry.digits);period.value=String(entry.period);
      form.append(label,settings,links,actions);const item=document.createElement("li");item.append(form);list.append(item);name.focus();
      form.onsubmit=async event=>{event.preventDefault();try{
        if(await authOwner()!==owner || !name.value.trim())return;
        await authenticator.save({...entry,name:name.value.trim(),digits:Number(digits.value),period:period.valueAsNumber,sites:sitesFrom(links)});queueSync();await showAuthenticator();
      }catch{el("auth-status").textContent="Check the title and site addresses.";}};
    };
    row.append(info,copy,edit);list.append(row);
  }
  async function refresh(){
    if(generation!==authRender || el("auth-pane").hidden)return;
    if(await authOwner()!==owner){await showAuthenticator();return;}
    const now=Date.now();
    let expires=Infinity;
    for(const item of codes){
      const {entry,value,row}=item;
      const result=await authenticator.generate(entry,now);value.textContent=result.code;
      if(item.expires!==result.expires){
        row.querySelector(".totp-clock")?.remove();
        row.prepend(totpClock(entry.period,result.expires));
        item.expires=result.expires;
      }
      expires=Math.min(expires,result.expires);
    }
    if(generation===authRender) authTimer=setTimeout(refresh,Math.max(1,expires-Date.now()));
  }
  await refresh();
}
el("scan-page").onclick=async()=>{
  closeAuthMenu();
  const status=el("auth-status"), generation=authRender;
  status.textContent="Scanning this page…";
  try {
    const [tab]=await api.tabs.query({active:true,currentWindow:true});
    if(!tab?.url?.startsWith("https://"))throw new AuthenticatorInputError("Open the HTTPS account setup page and scan again.");
    const screenshot=await api.tabs.captureVisibleTab(tab.windowId,{format:"png"});
    const [current]=await api.tabs.query({active:true,windowId:tab.windowId});
    if(current?.id!==tab.id || current.url!==tab.url)throw new AuthenticatorInputError("The active page changed. Scan again.");
    const payload=await readQr(await (await fetch(screenshot)).blob(),"Show the entire authenticator QR code on the page and scan again.");
    if(!/^otpauth:\/\/totp\/|^otpauth-migration:\/\/offline\?/i.test(payload))
      throw new AuthenticatorInputError("This QR code does not contain an authenticator setup link.");
    if(generation!==authRender)return;
    openAuthForm();
    await loadFound([],payload);
  } catch(cause) {
    if(generation===authRender)status.textContent=cause instanceof AuthenticatorInputError ? cause.message : "Could not scan this tab. Import the QR image or create it from its setup key.";
  }
};
async function readQr(file, missingMessage="No QR code found. Choose a clear image of the entire QR code.") {
  const image=await createImageBitmap(file);
    const scale=Math.min(1,1600/Math.max(image.width,image.height));
    const canvas=document.createElement("canvas");
    canvas.width=Math.max(1,Math.round(image.width*scale));canvas.height=Math.max(1,Math.round(image.height*scale));
    const ctx=canvas.getContext("2d");ctx.drawImage(image,0,0,canvas.width,canvas.height);image.close();
    const pixels=ctx.getImageData(0,0,canvas.width,canvas.height);
    const result=jsQR(pixels.data,pixels.width,pixels.height);
    if(!result)throw new AuthenticatorInputError(missingMessage);
    return result.data;
}
el("auth-form").onsubmit=async event=>{
  event.preventDefault();
  const button=event.currentTarget.querySelector(".primary");
  const owner=await authOwner(), text=el("auth-secret").value.trim(), chosen=found;
  const error=el("import-error");
  error.textContent="";
  if(!owner){error.textContent="Sign in again to add an authenticator.";return;}
  if(chosen?.loading)return;
  if(!chosen && !text){error.textContent="Enter a setup key or link.";return;}
  if(chosen && !chosen.keep.some(Boolean)){error.textContent="Choose at least one account to add.";return;}
  if(button.disabled)return;
  button.disabled=true;
  let fallback="Enter a valid HTTPS site address.";
  try {
    const sites=sitesFrom(el("auth-sites"));
    const exportable=true;
    let entries, parts=[], skipped=0, bulk;
    if(chosen){
      fallback="Could not read the accounts again. Choose the file or scan again.";
      const result=await parseSources(chosen.inputs,exportable);
      if(result.entries.length!==chosen.entries.length) throw new Error("changed");
      bulk=result.entries.length>1; parts=result.parts; skipped=result.skipped;
      entries=result.entries.map((entry,index)=>({...entry,name:chosen.names[index].trim() || entry.name,sites:bulk ? [] : sites}))
        .filter((_,index)=>chosen.keep[index]);
    } else {
      const title=el("auth-title").value.trim();
      const name=title || (sites.length ? new URL(sites[0]).hostname : "Authenticator");
      let input=text;
      if(!timing.disabled){
        const params=new URLSearchParams({secret:text.replace(/\s/g,""),digits:timing.querySelector("select").value,period:timing.querySelector("input").value});
        input="otpauth://totp/"+encodeURIComponent(name)+"?"+params;
      }
      fallback="Check that the full authenticator link was pasted.";
      const result=await importTotp(input,name,exportable);
      if(!result.entries.length){error.textContent="No supported time-based accounts found.";return;}
      bulk=result.entries.length>1;
      skipped=result.skipped;
      if(result.total>1) parts.push(result.part+"/"+result.total);
      entries=result.entries.map(entry=>({...entry,name:bulk ? entry.name : title || entry.name,sites:bulk ? [] : sites}));
    }
    if(await authOwner()!==owner || found!==chosen)return;
    fallback="Could not save to browser storage. Try again.";
    await authenticator.saveAll(entries.map(entry=>({...entry,owner})));
    queueSync();
    resetAuthForm();
    await showAuthenticator();
    el("auth-status").textContent=(entries.length===1 ? "1 account added." : entries.length+" accounts added.")+
      (parts.length?" Transfer parts "+parts.join(", ")+".":"")+(skipped?" "+skipped+" skipped.":"")+(bulk?" Link sites per account.":"");
  } catch (cause) {say(error,cause instanceof AuthenticatorInputError ? cause.message : fallback);}
  finally {button.disabled=false;}
};

for (const id of ["email","local","connect","enable"]) loadingButton(id);

// pAutofill desktop app: shown when it runs on this computer or this browser is connected to it.
const desktopApp="http://127.0.0.1:47835";
let desktopDetected=false;
async function showDesktopApp(){
  const {bridgeToken}=await api.storage.local.get("bridgeToken");
  const {bridgeAsk,bridgeNote}=await api.storage.session.get(["bridgeAsk","bridgeNote"]);
  const connected=!!bridgeToken;
  el("desktop-app").hidden=!connected && !desktopDetected;
  el("bridge-label").textContent=connected?"Disconnect desktop app":"Connect desktop app";
  el("bridge-state").textContent=connected ? bridgeNote || (desktopDetected?"Connected":"Connected · app not running") : {
    waiting:"Click Allow in pAutofill to finish.",
    denied:"pAutofill didn’t allow it. Choose Connect to retry.",
    expired:"No answer from pAutofill. Choose Connect again.",
    unreachable:"pAutofill closed. Open it and try again."
  }[bridgeAsk?.state] ?? "Share your sign-in and authenticators with the app";
}
el("bridge").onclick=async()=>{
  const {bridgeToken}=await api.storage.local.get("bridgeToken");
  try{
    if(bridgeToken){
      if(!await api.runtime.sendMessage({type:"bridge:disconnect"}))throw Error();
      status("Disconnected from the desktop app.");
    }else{
      if(!await api.runtime.sendMessage({type:"bridge:connect"}))throw Error();
      status("Click Allow in pAutofill to finish.");
    }
  }catch{status("Could not reach pAutofill on this computer. Open it and try again.");}
  await showDesktopApp();
};
loadingButton("bridge");
api.storage.onChanged.addListener((changes,area)=>{
  if((area==="local" && changes.bridgeToken) || (area==="session" && (changes.bridgeAsk || changes.bridgeNote)))void showDesktopApp();
});
(async()=>{
  try{
    const r=await fetch(desktopApp+"/.well-known/pautofill",{credentials:"omit",redirect:"error",cache:"no-store",signal:AbortSignal.timeout(1200)});
    desktopDetected=r.ok && (await r.json()).service==="pautofill";
  }catch{desktopDetected=false;}
  await showDesktopApp();
  // Opening the popup also reconnects the app's event stream if the worker had stopped.
  if(desktopDetected)void api.runtime.sendMessage({type:"bridge:wake"}).catch(()=>{});
})();

// Exporting has its own page, to choose the accounts and the file format.
el("export-auth").onclick=async()=>{
  try {
    if (!await api.runtime.sendMessage({type:"ui:open-tab",url:api.runtime.getURL("export.html")})) throw Error();
    window.close();
  } catch { status("Could not open export. Try again."); }
};
loadingButton("export-auth");

// Authenticators sync on their own: after signing in, every five minutes, and when the popup
// opens, which shows what other devices added. A problem with syncing shows on the tab.
let syncProblem="";
(async()=>{
  const owner=await authOwner();
  if(!owner)return;
  const result=await api.runtime.sendMessage({type:"vault:sync"}).catch(()=>null);
  if(await authOwner()!==owner || !result?.message)return;
  syncProblem=/^Synced /.test(result.message)?"":result.message;
  if(!el("auth-pane").hidden && el("auth-form").hidden && authMenu.hidden)await showAuthenticator();
})();
function queueSync(){
  void api.runtime.sendMessage({type:"vault:sync"}).catch(()=>{});
}


