const api=globalThis.browser??chrome;
const el=id=>document.getElementById(id);
const local="http://127.0.0.1:47832";
function status(text){el("status").textContent=text}
const hosted="https://na.sms.papamo.dev/free/v1";
let customServer=local+"/v1";
let custom=false, popupAccount, tabChosen=false;
// Two states: connected (turn sites off, disconnect), or not (one Sign in button). A self-hosted
// archive is a link away.
function show(pair){
  const connected=!!pair;
  el("signed-out").hidden=connected||custom;
  el("custom").hidden=connected||!custom;
  const verified=popupAccount && pair?.subject===popupAccount.subject && localStorage.getItem("emailVerifiedFor")===popupAccount.subject;
  el("copy-alias").hidden=!popupAccount;
  el("email-section").hidden=!!verified || (custom&&!connected);
  el("manage-inboxes").hidden=!verified;
  el("account-logout").hidden=!popupAccount;
  if(!tabChosen) selectPane(connected?"codes":"settings");
  el("signed-in").hidden=!connected;
  el("site").hidden=!connected;
  el("lock").hidden=!connected;
  // Back from the self-hosted form to the two choices.
  el("mode").hidden=connected||!custom;
  if(connected)el("who").textContent=pair.username||(pair.server===hosted?"your Papamo account":new URL(pair.server).host);
  el("server").value=customServer;
}
el("mode").onclick=()=>{custom=false;status("");show(null)};
el("self").onclick=()=>{custom=true;status("Enter the address and Browser autofill token from pSMS Settings, and your recovery words.");show(null)};
let currentTab;
let blockedSites=[];
let everywhere=false;
const tabOrigin=()=>currentTab?.url?.startsWith("https://")?new URL(currentTab.url).origin:"";
// Autofill is on for every site unless you turn it off here.
function showSite(){
  const origin=tabOrigin();
  const on=everywhere && origin && !blockedSites.includes(origin);
  el("enable").hidden=everywhere && !origin;
  el("enable").textContent=!everywhere?"Turn on autofill":on?"Turn off on this site":"Turn on for this site";
}
async function detect(){
  const {server,blockedSites:blocked=[]}=await api.storage.local.get(["server","blockedSites"]);
  blockedSites=blocked;
  if(server && server!==hosted){customServer=server;custom=true}
  const [tab]=await api.tabs.query({active:true,currentWindow:true});
  currentTab=tab;
  // Firefox asks for site access separately from installing.
  everywhere=await api.permissions.contains({origins:["https://*/*"]});
  showSite();
  const {pair,autofillAccount}=await api.storage.session.get(["pair","autofillAccount"]);
  popupAccount=autofillAccount?.expires>Date.now()?autofillAccount:null;
  show(pair);
  if(pair){status(everywhere?"Codes appear under verification code fields.":"Turn on autofill to fill codes on sign-in pages.");return}
  // pSMS running on this computer: the quickest way in, approved in the app.
  try{
    const r=await fetch(local+"/.well-known/psms",{redirect:"error",signal:AbortSignal.timeout(1200)});
    if((await r.json()).service==="psms")el("here").hidden=false;
  }catch{}
  const {localAsk}=await api.storage.session.get("localAsk");
  status(localAsk?.state==="waiting"?"Waiting for you to click Allow in pSMS…":"");
}
async function customKey(input) {
  const value=input.trim();
  if(value.length===32 && !/\s/.test(value))return value;
  const words=value.toLowerCase().split(/\s+/);
  if(words.length!==12)return null;
  const list=await (await fetch(api.runtime.getURL("english.json"))).json();
  const indexes=words.map(word=>list.indexOf(word));
  if(indexes.includes(-1))return null;
  const bits=indexes.map(i=>i.toString(2).padStart(11,"0")).join("");
  const entropy=Uint8Array.from(bits.slice(0,128).match(/.{8}/g),b=>parseInt(b,2));
  const digest=new Uint8Array(await crypto.subtle.digest("SHA-256",entropy));
  if(parseInt(bits.slice(128),2)!==(digest[0]>>4))return null;
  return Array.from(entropy,b=>b.toString(16).padStart(2,"0")).join("");
}
el("connect").onclick=async()=>{
  try{
    const u=new URL(el("server").value);
    if(u.username||u.password||u.search||u.hash||!(u.protocol==="https:" || (u.protocol==="http:" && u.hostname==="127.0.0.1")))throw Error();
    const key=await customKey(el("key").value),token=el("token").value.trim();
    if(!key || !/^[a-f\d]{64}$/i.test(token)){status("Enter your 12-word backup or original key and a browser autofill token.");return}
    if(!await api.permissions.request({origins:[u.protocol+"//"+u.hostname+"/*"]}))return;
    const server=u.href.replace(/\/+$/,"");
    const r=await fetch(server+"/otp/recent",{headers:{Authorization:"Bearer "+token},redirect:"error",credentials:"omit",cache:"no-store",signal:AbortSignal.timeout(5000)});
    if(!r.ok){status("Connection denied. Check the server and the Browser autofill token.");return}
    await api.storage.local.set({server});await api.storage.session.set({pair:{key,token,server}});
    el("key").value=el("token").value="";show({server});status("Connected. Codes appear under verification code fields.");
  }catch{status("Could not connect. Check the server address and try again.")}
};
el("lock").onclick=async()=>{await api.storage.session.remove(["pair","signin"]);show(null);status("Disconnected. Sign in again to use autofill.")};
el("enable").onclick=async()=>{
  try{
    if(!everywhere){
      if(!await api.permissions.request({origins:["https://*/*"]}))return;
      everywhere=true;showSite();status("On. Codes appear under verification code fields.");return
    }
    const origin=tabOrigin();
    if(!origin)return;
    const off=!blockedSites.includes(origin);
    blockedSites=blockedSites.filter(s=>s!==origin);
    if(off)blockedSites.push(origin);
    await api.storage.local.set({blockedSites});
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
  if(changes.pair?.newValue){show(changes.pair.newValue);status("Connected. Codes appear under verification code fields.")}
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
  const key=await crypto.subtle.importKey("raw",new TextEncoder().encode(pair.key),"AES-GCM",false,["decrypt"]);
  const rows=[];
  for (const row of await response.json()) {
    try {
      const bytes=Uint8Array.from(atob(row.body),c=>c.charCodeAt(0));
      const plaintext=await crypto.subtle.decrypt({name:"AES-GCM",iv:bytes.slice(0,12)},key,bytes.slice(12));
      const message=JSON.parse(new TextDecoder().decode(plaintext));
      const host=/^@([a-z\d.-]+) #\d{4,8}$/i.exec(message.body.trimEnd().split(/\r?\n/).pop())?.[1]??"";
      const item=extractSuggestion(message,host,row.archived_at,Date.now(),true);
      if (item) rows.push({owner,source:"SMS",label:host||item.sender,code:item.code,expires:item.expires});
    } catch { /* Ignore records encrypted with another inbox key. */ }
  }
  if ((await api.storage.session.get("pair")).pair?.token===pair.token) await recentCodes.add(rows);
}

function popupIcon(name) {
  const svg=document.createElementNS("http://www.w3.org/2000/svg","svg");
  const use=document.createElementNS(svg.namespaceURI,"use");
  use.setAttribute("href","popup-icons.svg#"+name);
  svg.setAttribute("class","icon");svg.setAttribute("aria-hidden","true");svg.append(use);
  return svg;
}
el("search-codes").oninput=()=>void renderRecent();
let renderGeneration=0, expiryTimer;
async function renderRecent() {
  const generation=++renderGeneration;
  const {pair,autofillAccount}=await api.storage.session.get(["pair","autofillAccount"]);
  const smsOwner=pair?.token ? await smsHistoryOwner(pair) : null;
  const owner=autofillAccount?.expires>Date.now() ? "account:"+autofillAccount.subject : null;
  const rows=(await recentCodes.list()).filter(row=>row.owner===owner || row.owner===smsOwner || row.owner.startsWith("receiver:"));
  const [active]=await api.tabs.query({active:true,currentWindow:true});
  const origin=active?.url?.startsWith("https://") ? new URL(active.url).origin : null;
  if (owner && origin) {
    const entries=await authenticator.list(autofillAccount.subject);
    const linked=entries.filter(entry=>entry.sites.includes(origin));
    const generated=await Promise.all(linked.map(async entry=>({
      ...await authenticator.generate(entry), entry, source:"Authenticator", label:entry.name
    })));
    rows.unshift(...generated);
  }
  if (generation!==renderGeneration) return;
  clearTimeout(expiryTimer);
  const list=el("recent-list");
  list.replaceChildren();
  const query=el("search-codes").value.trim().toLowerCase();
  const matches=rows.filter(row=>[row.label,row.source,row.code].join(" ").toLowerCase().includes(query));
  el("recent-empty").hidden=matches.length>0;
  el("recent-empty").textContent=query?"No matching codes.":"New codes will appear here.";
  for (const row of matches) {
    const li=document.createElement("li"), info=document.createElement("div");
    const label=document.createElement("small"), value=document.createElement("strong"), copy=document.createElement("button");
    label.textContent=[row.source,row.label].filter(Boolean).join(" · ");
    value.textContent=row.code;
    copy.append(popupIcon("copy"));copy.title="Copy code";
    copy.setAttribute("aria-label","Copy "+row.source+" code "+row.code);
    copy.onclick=async()=>{
      if (!row.entry && row.expires<=Date.now()) { await renderRecent();return; }
      try {
        let code=row.code;
        if(row.entry){
          const [tab]=await api.tabs.query({active:true,currentWindow:true});
          if(!tab?.url?.startsWith("https://") || !row.entry.sites.includes(new URL(tab.url).origin) || await authOwner()!==row.entry.owner){await renderRecent();return;}
          code=(await authenticator.generate(row.entry)).code;
        }
        await navigator.clipboard.writeText(code);copy.replaceChildren(popupIcon("check"));el("copy-status").textContent="Code copied."; }
      catch { el("copy-status").textContent="Select the code to copy it manually."; }
    };
    info.append(label,value);const badge=document.createElement("span");badge.className=row.source==="SMS"?"source sms":"source";badge.append(popupIcon(row.entry?"shield-check":row.source==="SMS"?"message-square":"mail"));li.append(badge,info,copy);list.append(li);
  }
  if (rows.length) expiryTimer=setTimeout(renderRecent,Math.max(0,Math.min(...rows.map(row=>row.expires))-Date.now()));
}
api.storage.onChanged.addListener((changes,area)=>{
  if(area==="session" && (changes.recentCodes || changes.autofillAccount || changes.pair)) void renderRecent();
});
void renderRecent();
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
    status("Email alias copied.");
  } catch {status("Could not copy your email alias. Try again.");}
};
loadingButton("copy-alias");
el("account-logout").onclick=async()=>{
  await api.storage.session.remove(["autofillAccount","pair","signin","recentCodes"]);
  popupAccount=null;show(null);selectPane("settings");status("Logged out.");
};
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
  add.onclick=()=>append("").focus();
  group.append(legend,rows,add);
  return group;
}
function sitesFrom(group) {
  const values=Array.from(group.querySelectorAll("input"), input=>input.value.trim()).filter(Boolean);
  return [...new Set(values.map(authenticator.origin))];
}
async function authOwner() {
  const {autofillAccount}=await api.storage.session.get("autofillAccount");
  return autofillAccount?.expires>Date.now()?autofillAccount.subject:null;
}
async function showAuthenticator() {
  const owner=await authOwner();
  const list=el("auth-list");list.replaceChildren();
  el("auth-form").hidden=!owner;
  el("auth-status").textContent=owner?"":"Sign in with Papamo in Settings to add an authenticator.";
  if(!owner)return;
  if(!el("auth-sites").children.length) el("auth-sites").append(siteEditor([tabOrigin()]));
  for(const entry of await authenticator.list(owner)) {
    const section=document.createElement("section"),name=document.createElement("input"),links=siteEditor(entry.sites);
    const title=document.createElement("label");title.textContent="Title";title.append(name);
    name.value=entry.name;name.maxLength=120;
    const save=document.createElement("button"),copy=document.createElement("button"),remove=document.createElement("button");
    save.textContent="Save changes";copy.textContent="Copy code";remove.textContent="Remove";
    save.onclick=async()=>{try{
      const sites=sitesFrom(links);
      if(await authOwner()!==owner)return;
      if(!name.value.trim()){name.focus();return;}
      await authenticator.save({...entry,name:name.value.trim(),sites});el("auth-status").textContent="Changes saved.";
    }catch{el("auth-status").textContent="Enter one HTTPS site per row.";}};
    copy.onclick=async()=>{if(await authOwner()===owner){await navigator.clipboard.writeText((await authenticator.generate(entry)).code);el("auth-status").textContent="Code copied.";}};
    remove.onclick=async()=>{if(confirm("Remove this authenticator from this browser?") && await authOwner()===owner){await authenticator.remove(entry.id);await showAuthenticator();}};
    section.append(title,links,save,copy,remove);list.append(section);
  }
}
async function readQr(file) {
  const image=await createImageBitmap(file);
    const scale=Math.min(1,1600/Math.max(image.width,image.height));
    const canvas=document.createElement("canvas");
    canvas.width=Math.max(1,Math.round(image.width*scale));canvas.height=Math.max(1,Math.round(image.height*scale));
    const ctx=canvas.getContext("2d");ctx.drawImage(image,0,0,canvas.width,canvas.height);image.close();
    const pixels=ctx.getImageData(0,0,canvas.width,canvas.height);
    const result=jsQR(pixels.data,pixels.width,pixels.height);
    if(!result)throw Error();
    return result.data;
}
el("auth-form").onsubmit=async event=>{
  event.preventDefault();
  const owner=await authOwner(), file=el("qr").files[0], text=el("auth-secret").value.trim();
  if(!owner)return;
  if(Boolean(file)===Boolean(text)){el("auth-status").textContent="Paste a setup key or link, or choose one QR image.";return;}
  if(file && file.size>8*1024*1024){el("auth-status").textContent="Choose a QR image under 8 MB.";return;}
  const button=event.currentTarget.querySelector(".primary");
  button.disabled=true;
  try {
    const sites=sitesFrom(el("auth-sites"));
    const title=el("auth-title").value.trim();
    const entry=await authenticator.parseInput(file ? await readQr(file) : text,title || (sites.length ? new URL(sites[0]).hostname : "Authenticator"));
    if(await authOwner()!==owner)return;
    await authenticator.save({...entry,name:title || entry.name,owner,sites});
    el("auth-form").reset();el("auth-sites").replaceChildren();
    await showAuthenticator();el("auth-status").textContent="Authenticator added.";
  } catch {el("auth-status").textContent="Check the setup key, TOTP link or QR image and each site address.";}
  finally {button.disabled=false;}
};

for (const id of ["email","local","connect","enable"]) loadingButton(id);
