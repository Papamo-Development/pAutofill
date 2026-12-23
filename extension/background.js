if (typeof importScripts === "function") importScripts("match.js","totp.js","vault.js","recent.js","usage.js","bridge.js","lock.js","health.js");
const api = globalThis.browser ?? chrome;
// 0.3 and earlier added a script per site you enabled; every site now gets one from the
// manifest, so drop the old ones.
api.runtime.onInstalled.addListener(() => {
  api.scripting.unregisterContentScripts().catch(() => {});
  api.storage.local.remove(["sites","unboundSites","strictSites"]).catch(() => {});
});
async function authorizedPair(sender) {
  if (sender.frameId !== 0 || !sender.tab?.active || !sender.url) return null;
  const site = new URL(sender.url);
  if (site.protocol !== "https:" || !await api.permissions.contains({origins:[site.protocol+"//"+site.hostname+"/*"]})) return null;
  // A code tagged for this site (@site #code) wins; otherwise any recent code is offered.
  const {blockedSites=[],server} = await api.storage.local.get(["blockedSites","server"]);
  if (blockedSites.includes(site.origin) || !server) return null;
  const {pair} = await api.storage.session.get("pair");
  if (pair?.server !== server || !pair?.key || !pair?.token) return null;
  return {site, server, pair, unbound: true};
}
async function smsSuggestion(sender) {
  const allowed = await authorizedPair(sender);
  if (!allowed) return null;
  const {site, server, pair, unbound} = allowed;
  const response = await fetch(server+"/otp/recent",{headers:{Authorization:"Bearer "+pair.token},redirect:"error",cache:"no-store",credentials:"omit",signal:AbortSignal.timeout(4000)});
  if (!response.ok) return null;
  const key = await crypto.subtle.importKey("raw",new TextEncoder().encode(pair.key),"AES-GCM",false,["decrypt"]);
  // A site-tagged code always wins. Otherwise use the newest untagged code, if the site allows them.
  let best = null;
  for (const row of await response.json()) {
    try {
      const bytes=Uint8Array.from(atob(row.body),ch=>ch.charCodeAt(0));
      const clear=await crypto.subtle.decrypt({name:"AES-GCM",iv:bytes.slice(0,12)},key,bytes.slice(12));
      const result=extractSuggestion(JSON.parse(new TextDecoder().decode(clear)),site.hostname,row.archived_at,Date.now(),unbound);
      if(result && (!best || (result.verified && !best.verified) || (result.verified === best.verified && result.expires > best.expires))) best = result;
    } catch { /* Other archive keys may occur in the same inbox. */ }
  }
  if (!best) return null;
  const current = await authorizedPair(sender);
  return current?.pair.token === pair.token && current.server === server && (best.verified || current.unbound) ? best : null;
}
async function suggest(sender, offer) {
  if (sender.frameId !== 0 || !sender.tab?.active || !sender.url?.startsWith("https://")) return null;
  // Nothing is offered while pAutofill is locked; filling a code counts as using it.
  if (await pautofillLock.isLocked()) return null;
  if (offer) await pautofillLock.touch();
  const origin = new URL(sender.url).origin;
  const {blockedSites=[]} = await api.storage.local.get("blockedSites");
  if (blockedSites.includes(origin)) return null;
  if (typeof offer==="string" && offer.startsWith("totp:")) {
    const entries=await linkedAuthenticators(origin);
    const selected=entries.find(entry=>"totp:"+entry.id===offer);
    if(!selected)return null;
    await totpUsage.record(selected.owner,origin,selected.id).catch(()=>{});
    return authenticator.generate(selected);
  }
  // Email codes come from the setup tab or, when connected, the desktop app; a code is filled once.
  if (typeof offer==="string" && offer.startsWith("app:")) return bridge.redeem(offer);
  if (offer) {
    const result = await api.runtime.sendMessage({type:"email:redeem",origin,offer}).catch(()=>null);
    if (result?.code) await bridge.markUsed(result.code,result.expires).catch(()=>{});
    return result;
  }
  bridge.wake();
  const email = await bridge.emailOption(await api.runtime.sendMessage({type:"email:read",origin}).catch(()=>null)).catch(()=>null);
  const entries=await linkedAuthenticators(origin);
  const other=email?.expires > Date.now() ? email : await smsSuggestion(sender).catch(()=>null);
  const now=Date.now();
  // Entries used on this site before carry when, so the suggestion lists them under "Recent".
  const usage=entries.length ? await totpUsage.load(entries[0].owner).catch(()=>({})) : {};
  const options=await Promise.all(entries.map(async entry=>({
    ...await authenticator.generate(entry,now), offer:"totp:"+entry.id, authenticatorName:entry.name, period:entry.period,
    ...(usage[origin]?.[entry.id] ? {recent:usage[origin][entry.id]} : {})
  })));
  if(other?.expires>now) options.unshift(other);
  if(!options.length)return null;
  return {...options[0],alternatives:options.slice(1)};
}
// Entries offered on a page: linked to the site, used there before, or named after it, as an
// account added from a QR code ("GitHub:ana") is before it is first used. Linked and used ones
// come first.
async function linkedAuthenticators(origin) {
  const {owner}=await authenticator.owner();
  if(!owner)return [];
  const usage=await totpUsage.load(owner).catch(()=>({}));
  const named=namedAfterSite(origin);
  const offered=(await authenticator.list(owner)).filter(entry=>entry.sites.includes(origin) || usage[origin]?.[entry.id] || named(entry));
  return totpUsage.orderEntries(usage,origin,offered,offered.filter(entry=>entry.sites.includes(origin)).map(entry=>entry.id));
}
api.runtime.onMessage.addListener((msg,sender,respond)=>{
  const unified = sender.url === api.runtime.getURL("setup.html");
  if (msg?.type === "email:arrival" && (unified || sender.url?.split("?")[0] === api.runtime.getURL("email.html"))) {
    api.tabs.query({active:true}).then(tabs => Promise.all(tabs.filter(tab => unified ? tab.url?.startsWith("https://") : tab.url?.startsWith(msg.origin+"/"))
      .map(tab => api.tabs.sendMessage(tab.id,{type:"email:refresh"}).catch(()=>{})))).catch(()=>{});
    return false;
  }
  if(msg?.type === "email:accept" && typeof msg.offer==="string"){suggest(sender,msg.offer).then(respond,()=>respond(null));return true;}
  if(msg?.type !== "psms:suggest") return false;
  suggest(sender).then(respond,()=>respond(null));
  return true;
});

api.runtime.onConnect.addListener(port => {
  if (port.name !== "psms:arrivals") return;
  const controller = new AbortController();
  let watchdog;
  const resetTimeout = () => {
    clearTimeout(watchdog);
    watchdog = setTimeout(() => controller.abort(), 35000);
  };
  const changed = (changes, area) => {
    if ((area === "session" && changes.pair) ||
        (area === "local" && (changes.blockedSites || changes.server))) controller.abort();
  };
  port.onDisconnect.addListener(() => controller.abort());
  api.storage.onChanged.addListener(changed);
  async function listen() {
    const allowed = await authorizedPair(port.sender);
    if (!allowed || controller.signal.aborted) return;
    resetTimeout();
    const response = await fetch(allowed.server + "/otp/events", {
      headers: {Authorization: "Bearer " + allowed.pair.token, Accept: "text/event-stream"},
      credentials: "omit", cache: "no-store", redirect: "error", signal: controller.signal,
    });
    if (!response.ok || !response.headers.get("content-type")?.startsWith("text/event-stream")) return;
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let buffer = "";
    while (!controller.signal.aborted) {
      const {done, value} = await reader.read();
      if (done) return;
      resetTimeout();
      buffer += decoder.decode(value, {stream:true});
      let boundary;
      while ((boundary = /\r?\n\r?\n/.exec(buffer))) {
        const frame = buffer.slice(0, boundary.index);
        buffer = buffer.slice(boundary.index + boundary[0].length);
        const type = /^event: *(ready|arrival)\r?$/m.exec(frame)?.[1];
        if (type) port.postMessage({type});
      }
      if (buffer.length > 4096) return;
    }
  }
  listen().catch(() => {}).finally(() => {
    controller.abort();
    clearTimeout(watchdog);
    api.storage.onChanged.removeListener(changed);
    port.disconnect();
  });
});

const hostedInbox = "https://www.papamo.dev/sms/inbox";
const hostedApi = "https://na.sms.papamo.dev/free/v1";
api.runtime.onMessage.addListener((msg, sender, reply) => {
  if (msg?.type !== "psms:signin" || ![api.runtime.getURL("popup.html"),api.runtime.getURL("setup.html")].includes(sender.url)) return false;
  (async () => {
    const quiet=msg.quiet===true && sender.url===api.runtime.getURL("setup.html");
    const {autofillAccount:account,signin:pending}=await api.storage.session.get(["autofillAccount","signin"]);
    if(quiet && (!account || account.expires<=Date.now()))throw Error();
    if(pending?.setupTab===sender.tab?.id && pending?.subject===account?.subject && pending?.expires>Date.now()){
      const existing=await api.tabs.get(pending.id).catch(()=>null);
      if(existing){if(!quiet)await showTab(existing.id);return;}
    }
    const tab = await api.tabs.create({url:"about:blank",active:!quiet});
    await api.storage.session.set({signin:{id:tab.id, setupTab:sender.url===api.runtime.getURL("setup.html")?sender.tab?.id:null, subject:sender.url===api.runtime.getURL("setup.html")?account?.subject:null, expires:Date.now()+600000}});
    await api.tabs.update(tab.id,{url:hostedInbox});
    if(!quiet)await api.windows.update(tab.windowId,{focused:true});
  })().then(()=>reply(true),()=>reply(false));
  return true;
});
const connecting = new Set();
async function showTab(id){ try { const tab=await api.tabs.update(id,{active:true}); await api.windows.update(tab.windowId,{focused:true}); } catch {} }
api.tabs.onUpdated.addListener(async (id, change, tab) => {
  // Sent to sign in: bring the tab forward.
  if(change.status === "complete" && tab.url?.startsWith("https://www.papamo.dev/login")){
    const {signin} = await api.storage.session.get("signin");
    if(signin?.id === id)await showTab(id);
    return;
  }
  if(change.status !== "complete" || tab.url?.split(/[?#]/)[0] !== hostedInbox || connecting.has(id))return;
  const {signin} = await api.storage.session.get("signin");
  if(signin?.id !== id || signin.expires < Date.now())return;
  connecting.add(id);
  try {
    // A few quiet tries; if the page still needs a sign-in or the recovery kit, show it.
    let quiet = null;
    for (let i = 0; i < 6 && quiet?.state !== "connected"; i++) {
      const [probe] = await api.scripting.executeScript({target:{tabId:id},world:"MAIN",func:async()=>{
        const r = await window.connectPapamoAutofill?.();
        return r?.state === "needs-key" ? {state:"needs-key"} : r;
      }});
      quiet = probe?.result;
      if (quiet?.state === "needs-key") break;
      if (quiet?.state !== "connected") await new Promise(r => setTimeout(r, 1000));
    }
    if (quiet?.state !== "connected") await showTab(id);
    const [response] = quiet?.state === "connected" ? [{result:quiet}] : await api.scripting.executeScript({target:{tabId:id},world:"MAIN",func:async (deadline)=>{
      if(location.origin!=="https://www.papamo.dev" || location.pathname!=="/sms/inbox")return;
      while(Date.now()<deadline) {
        const result=await window.connectPapamoAutofill?.();
        if(result?.state==="connected")return result;
        // The page asks for the recovery kit itself; keep waiting until it's chosen.
        await new Promise(resolve=>setTimeout(resolve,1200));
      }
    },args:[signin.expires]});
    const result=response?.result;
    const pending=(await api.storage.session.get("signin")).signin;
    if(pending?.id!==id || pending.expires!==signin.expires || pending.expires<Date.now() || !/^[0-9a-f]{64}$/.test(result?.token??"") || result?.key?.length!==32)return;
    if(signin.setupTab && (!signin.subject || String(result.subject)!==signin.subject)){
      await api.storage.session.remove("signin");
      await api.runtime.sendMessage({type:"setup:sms-mismatch"}).catch(()=>{});
      await showTab(signin.setupTab);return;
    }
    await api.storage.local.set({server:hostedApi});
    await api.storage.session.set({pair:{personalKit:result.personalKit===true,key:result.key,token:result.token,server:hostedApi,subject:String(result.subject??""),username:result.username}});
    await api.storage.session.remove("signin");
    if(signin.setupTab && (await api.tabs.get(id)).active)await showTab(signin.setupTab);
    if (quiet?.state === "connected" || signin.setupTab) {
      // Connected without needing you: close the quiet tab.
      await api.tabs.remove(id).catch(()=>{});
    } else {
      // Show the page's "Autofill is connected" confirmation.
      await api.scripting.executeScript({target:{tabId:id},world:"MAIN",func:(username)=>{
        if(location.origin==="https://www.papamo.dev" && location.pathname==="/sms/inbox")window.papamoAutofillConnected?.(username);
      },args:[result.username??""]});
    }
  } catch { /* A closed or navigated tab cancels the handoff. */ }
  finally { connecting.delete(id); }
});

// pVault on this computer: ask the app, which shows Allow / Don't allow, then collect the grant.
const localApi = "http://127.0.0.1:47832/v1";
api.runtime.onMessage.addListener((msg, sender, reply) => {
  if (msg?.type !== "psms:local-connect" || sender.url !== api.runtime.getURL("popup.html")) return false;
  (async () => {
    const r = await fetch(localApi + "/autofill/connect", {method:"POST", redirect:"error", credentials:"omit", cache:"no-store", signal:AbortSignal.timeout(4000)});
    if (!r.ok) throw Error();
    const {id} = await r.json();
    await api.storage.session.set({localAsk:{id, state:"waiting"}});
    reply(true);
    const until = Date.now() + 300000;
    while (Date.now() < until) {
      await new Promise(done => setTimeout(done, 1500));
      const check = await fetch(localApi + "/autofill/connect/" + id, {redirect:"error", credentials:"omit", cache:"no-store"}).catch(()=>null);
      if (!check?.ok) break;
      const answer = await check.json();
      if (answer.status === "waiting") continue;
      const g = answer.grant;
      if (answer.status === "approved" && g && /^[0-9a-f]{64}$/i.test(g.token) && typeof g.key === "string" && /^https?:\/\//.test(g.server)) {
        await api.storage.local.set({server:g.server});
        await api.storage.session.set({pair:{key:g.key, token:g.token, server:g.server.replace(/\/+$/,""), username:g.username}, localAsk:{id, state:"connected"}});
      } else {
        await api.storage.session.set({localAsk:{id, state:"denied"}});
      }
      return;
    }
    await api.storage.session.set({localAsk:{id, state:"expired"}});
  })().catch(() => reply(false));
  return true;
});

// Finish navigation in the background even if activating a tab closes the toolbar popup.
api.runtime.onMessage.addListener((msg,sender,reply)=>{
  if(msg?.type!=="ui:open-tab")return false;
  const source=sender.url?.split(/[?#]/)[0];
  if(sender.id!==api.runtime.id || !["popup.html","setup.html","email.html","lock.html"].some(p=>api.runtime.getURL(p)===source))return false;
  (async()=>{
    // This extension's own pages open once and come forward if already open.
    const own=["setup.html","export.html"].map(page=>api.runtime.getURL(page));
    if(!own.includes(msg.url) && new URL(msg.url).protocol!=="https:")return false;
    const existing=own.includes(msg.url)?(await api.tabs.query({url:msg.url}))[0]:null;
    const tab=existing?await api.tabs.update(existing.id,{active:true}):await api.tabs.create({url:msg.url,active:true});
    await api.windows.update(tab.windowId,{focused:true});
    return true;
  })().then(reply,()=>reply(false));
  return true;
});

const syncAlarm="pautofill-vault-sync";
function scheduleVaultSync(){
  api.alarms.create(syncAlarm,{periodInMinutes:5});
}
api.runtime.onInstalled.addListener(scheduleVaultSync);
api.runtime.onStartup.addListener(scheduleVaultSync);
// The desktop app bridge follows the cloud vault, so it also sends entries the vault just brought in.
const syncBridge=()=>bridge.syncAuthenticators().catch(()=>{});
api.alarms.onAlarm.addListener(alarm=>{
  if(alarm.name===syncAlarm)void authVault.synchronize().catch(()=>{}).finally(syncBridge);
  if(alarm.name===syncAlarm)void phoneHealth.refresh().catch(()=>{});
});
// Phone health (health.js): when the phone has stopped sending texts to pSMS, the toolbar
// button carries a "!" and the popup says why. Read at start, when an inbox connects and on
// the sync alarm, at most once in ten minutes.
async function showHealthBadge(){
  const found=await phoneHealth.current();
  await api.action.setBadgeText({text:found?"!":""});
  if(found){
    await api.action.setBadgeBackgroundColor({color:"#e2a100"});
    await api.action.setTitle({title:"pAutofill: "+found.title});
  }else await api.action.setTitle({title:"pAutofill"});
}
api.storage.onChanged.addListener((changes,area)=>{
  if(area==="session" && changes.pair)void phoneHealth.refresh().catch(()=>{});
  if((area==="session" && (changes.phoneHealth || changes.pair || changes.locked)) || (area==="local" && changes.healthDismissed))void showHealthBadge().catch(()=>{});
});
void phoneHealth.refresh().then(showHealthBadge).catch(()=>{});
api.runtime.onMessage.addListener((msg,sender,reply)=>{
  if(msg?.type!=="vault:sync" || sender.id!==api.runtime.id || sender.url!==api.runtime.getURL("popup.html"))return false;
  const done=authVault.synchronize();
  done.then(message=>reply({message}),
    ()=>reply({message:"Sync unavailable. Your authenticators are still on this device."}));
  void done.catch(()=>{}).finally(syncBridge);
  return true;
});
bridge.install();

// Locking (lock.js): at browser start, 10 minutes after the last use, after the computer slept and
// when the screen locks. While locked the toolbar opens the lock screen.
const lockAlarm="pautofill-lock";
async function showLock(){
  const page=await pautofillLock.page();
  await api.action.setPopup({popup:page?"lock.html":"popup.html"}).catch(()=>{});
}
async function checkLock(){
  const now=Date.now();
  const {lastUsed,lastTick}=await api.storage.session.get(["lastUsed","lastTick"]);
  await api.storage.session.set({lastTick:now, ...(lastUsed ? {} : {lastUsed:now})});
  // The alarm fires every minute; a longer gap means the computer slept.
  const slept=lastTick && now-lastTick>180000, idle=lastUsed && now-lastUsed>=pautofillLock.IDLE;
  if(slept || idle)await pautofillLock.lockNow();
}
(async()=>{
  // Once per browser session: storage.session starts empty when the browser starts.
  const {lockStarted}=await api.storage.session.get("lockStarted");
  if(!lockStarted){
    await api.storage.session.set({lockStarted:true});
    await pautofillLock.lockNow();
  }
  if(!await api.alarms.get(lockAlarm))api.alarms.create(lockAlarm,{periodInMinutes:1});
  await showLock();
})().catch(()=>{});
api.alarms.onAlarm.addListener(alarm=>{if(alarm.name===lockAlarm)void checkLock().catch(()=>{});});
api.idle?.onStateChanged.addListener(state=>{if(state==="locked")void pautofillLock.lockNow().catch(()=>{});});
api.storage.onChanged.addListener((changes,area)=>{
  if(area==="session" && ["locked","pair","autofillAccount","smsGrant","recoverySkipped"].some(key=>key in changes))void showLock();
  // Signing in, or unlocking the recovery kit, brings in the authenticators kept in pVault
  // straight away rather than at the next five-minute sync.
  if(area==="session" && (changes.pair?.newValue || changes.autofillAccount?.newValue))queueVaultSync();
});
let vaultSyncTimer;
function queueVaultSync(){
  clearTimeout(vaultSyncTimer);
  vaultSyncTimer=setTimeout(()=>void authVault.synchronize().catch(()=>{}).finally(syncBridge),500);
}
