const api = globalThis.browser ?? chrome;
const el = id => document.getElementById(id);
const setStatus = message => { el("status").textContent = message; };
// Email codes show here, so not while pAutofill is locked.
pautofillLock.page().then(locked => {
  if (locked) location.replace("lock.html?next=" + encodeURIComponent("email.html" + location.search));
});

const historyOwner="receiver:"+crypto.randomUUID();
let finishSetup;
let connection, otp, origin, expiry, confirmExpiry;
const selected = new URLSearchParams(location.search).get("site");
const hosted = "https://autofill.papamo.dev";
function progress(index) {
  [...el("steps").children].forEach((item,i)=>{
    item.classList.toggle("past",i<index);
    if (i===index) item.setAttribute("aria-current","step");
    else item.removeAttribute("aria-current");
  });
}
function step(name) {
  const pages = ["start","route","test"];
  for (const [index,id] of pages.entries()) {
    el(id).hidden = id !== name;
    if (id === name) progress([0,1,3][index]);
  }
  el("session").hidden = name === "start";
}
function routing(name) {
  if (!el("route").hidden) progress(name==="choose"?1:2);
  for (const id of ["choose","forward","filter"]) el(id).hidden = id !== name;
}
async function browserToken(signal) {
  // Extension-page storage is isolated from website content scripts.
  return navigator.locks.request("pautofill-browser-owner", async () => {
    const key = "hostedOwner";
    if (localStorage.getItem(key)) return localStorage.getItem(key);
    const response = await fetch(hosted+"/v1/browser",{method:"POST",signal,cache:"no-store",redirect:"error",credentials:"omit"});
    if (!response.ok) throw Error();
    const {token} = await response.json();
    if (!/^[a-f0-9]{64}$/.test(token)) throw Error();
    localStorage.setItem(key,token);
    return token;
  });
}
el("gmail").onclick = () => routing("forward");
el("confirmed").onclick = async () => {
  const active = connection;
  try {
    if (!finishSetup || !(await finishSetup()).ok) throw Error();
    if (active !== connection) return;
    el("confirm").hidden = true;
    el("confirm").removeAttribute("href");
    clearTimeout(confirmExpiry);
    routing("filter");
  } catch { if (active === connection) setStatus("Could not clear the pending confirmation. Try again."); }
};
el("filtered").onclick = () => { el("test-help").textContent="Keep your Gmail filter enabled for this alias."; step("test"); };
el("direct").onclick = () => { el("test-help").textContent="Use your copied alias as the email address when signing up."; step("test"); };
el("back").onclick = () => {step("route"); routing("choose");};

function reset() {
  void recentCodes.forget(historyOwner).catch(()=>{});
  connection?.abort();
  connection = otp = finishSetup = null;
  step("start");
  routing("choose");
  el("advanced").inert=false;
  clearTimeout(expiry);
  clearTimeout(confirmExpiry);
  el("confirm").hidden = true;
  el("confirm").removeAttribute("href");
  el("alias").textContent = "";
  el("copy").hidden = true;
  el("stop").disabled = true;
  el("connect").disabled = false;
  for (const id of ["site","server","token"]) el(id).disabled = false;
}
api.runtime.onMessage.addListener((message, sender, respond) => {
  if (sender.id !== api.runtime.id || sender.tab || message?.type !== "email:read" || message.origin !== origin || !otp || otp.expires <= Date.now()) return false;
  respond(otp);
  return false;
});
async function receive(line, privateKey, signal) {
  const event = await decryptEmailEvent(line,privateKey);
  const ttl = Math.min(300000, event.expires - Date.now());
  if (signal.aborted || !(ttl > 0)) return;
  if (event.kind === "gmail-confirmation") {
    const url = new URL(event.value);
    if (!/^https:\/\/(mail-settings|mail)\.google\.com\/mail\/vf-(?:[A-Za-z0-9_=-]+|(?:%5B|\[)[A-Za-z0-9_=-]+(?:%5D|\])-[A-Za-z0-9_=-]+)$/.test(url.href)) return;
    el("confirm").href = url.href;
    el("confirm").hidden = false;
    step("route"); routing("forward");
    setStatus("Confirmation received. Review the request on Google.");
    clearTimeout(confirmExpiry);
    confirmExpiry = setTimeout(() => { el("confirm").hidden=true; el("confirm").removeAttribute("href"); },ttl);
  } else if (event.kind === "otp" && /^(?=[A-Za-z]*\d)[A-Za-z0-9]{4,8}$/.test(event.value)) {
    void recentCodes.add([{owner:historyOwner,source:"Email",label:event.sender??"",code:event.value,expires:event.expires}]).catch(()=>{});
    otp = {code:event.value,expires:event.expires,sender:"email alias",verified:false};
    clearTimeout(expiry);
    expiry = setTimeout(() => { otp = null; },ttl);
    api.runtime.sendMessage({type:"email:arrival",origin}).catch(()=>{});
    setStatus("Code received. Return to the site's verification field.");
  }
}
el("connect").onclick = async () => {
  reset();
  const controller = connection = new AbortController();
  try {
    const custom = el("advanced").open;
    const server = new URL(custom ? el("server").value : hosted);
    const input = el("site").value.trim();
    const site = new URL(input.includes("://") ? input : "https://"+input);
    const manualToken = el("token").value.trim();
    if (site.protocol !== "https:" || site.username || site.password ||
        (custom && !/^[a-f0-9]{64}$/.test(manualToken)) || server.username || server.password || server.search || server.hash ||
        server.pathname !== "/" || !(server.protocol === "https:" || server.origin.startsWith("http://127.0.0.1:"))) throw Error();
    origin = site.origin;
    el("site").value = origin;
    el("connect").disabled = true;
    el("stop").disabled = false;
    for (const id of ["site","server","token"]) el(id).disabled = true;
    el("advanced").inert=true;
    const access={origins:[server.protocol+"//"+server.hostname+"/*",site.protocol+"//"+site.hostname+"/*"]};
    if (!await api.permissions.contains(access) && !await api.permissions.request(access)) throw Error();
    setStatus("Connecting…");
    const token = custom ? manualToken : await browserToken(controller.signal);
    const options = {method:"POST",headers:{"Content-Type":"application/json",Authorization:"Bearer "+token},
      credentials:"omit",redirect:"error",cache:"no-store",signal:controller.signal};
    const pair = await crypto.subtle.generateKey({name:"RSA-OAEP",modulusLength:2048,publicExponent:new Uint8Array([1,0,1]),hash:"SHA-256"},false,["wrapKey","unwrapKey"]);
    const spki = await crypto.subtle.exportKey("spki",pair.publicKey);
    const publicKey = btoa(String.fromCharCode(...new Uint8Array(spki)));
    const alias = await fetch(server.origin+"/v1/aliases",{...options,body:JSON.stringify({origin})});
    if (!alias.ok) throw Error();
    const {address} = await alias.json();
    finishSetup = () => fetch(server.origin+"/v1/setup/finish",{...options,body:JSON.stringify({origin})});
    const stream = await fetch(server.origin+"/v1/listen",{...options,body:JSON.stringify({origin,publicKey,onboarding:true})});
    if (!stream.ok || controller.signal.aborted) throw Error();
    el("token").value = "";
    el("alias").textContent = address;
    el("copy").hidden = false;
    for (const label of document.querySelectorAll(".domain")) label.textContent = site.host;
    step("route");
    setStatus("Listening for mail.");
    const reader = stream.body.pipeThrough(new TextDecoderStream()).getReader();
    let buffer = "";
    while (true) {
      const {done,value} = await reader.read();
      if (done) break;
      buffer += value;
      let newline;
      while ((newline = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0,newline);
        buffer = buffer.slice(newline+1);
        if (line) await receive(line,pair.privateKey,controller.signal);
      }
      if (buffer.length > 16384) throw Error();
    }
    throw Error();
  } catch {
    if (!controller.signal.aborted) { reset(); setStatus(el("advanced").open ? "Check your server, owner token, and HTTPS site, then reconnect." : "Could not connect. Check the website address and site access, then try again."); }
  }
};
window.addEventListener("pagehide",reset);
el("settings").onclick = () => { reset(); el("advanced").open=true; el("intro").textContent="Connect to your own receiver."; setStatus(""); el("server").focus(); };
el("stop").onclick = () => { reset(); setStatus("Disconnected."); };
el("copy").onclick = async () => {
  try { await navigator.clipboard.writeText(el("alias").textContent); setStatus("Alias copied. Listening for mail."); }
  catch { setStatus("Select the alias and copy it manually."); }
};

if (location.search === "?self=1") { el("advanced").open=true; el("server").value="http://127.0.0.1:47833"; }
else if (!selected) location.replace(api.runtime.getURL("setup.html"));
else if (selected) {
  try {
    const site = new URL(selected);
    if (site.protocol === "https:" && !site.username && !site.password) {
      el("site").value=site.origin;
      el("intro").textContent="Preparing your alias for "+site.host+"…";
      el("connect").click();
    }
  } catch { /* A directly opened setup page can accept a site manually. */ }
}
