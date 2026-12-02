const api = globalThis.browser ?? chrome;
const el = id => document.getElementById(id);
const setStatus = message => { el("status").textContent = message; };
const unpack = value => Uint8Array.from(atob(value), c => c.charCodeAt(0));
let connection, otp, origin, expiry, confirmExpiry;
const selected = new URLSearchParams(location.search).get("site");
if (selected) el("site").value = selected;
function reset() {
  connection?.abort();
  connection = otp = null;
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
  const packet = JSON.parse(line);
  const aes = await crypto.subtle.unwrapKey("raw", unpack(packet.key), privateKey, "RSA-OAEP", "AES-GCM", false, ["decrypt"]);
  const bytes = await crypto.subtle.decrypt({name:"AES-GCM",iv:unpack(packet.iv)},aes,unpack(packet.cipher));
  const event = JSON.parse(new TextDecoder().decode(bytes));
  const ttl = Math.min(300000, event.expires - Date.now());
  if (signal.aborted || !(ttl > 0)) return;
  if (event.kind === "gmail-confirmation") {
    const url = new URL(event.value);
    if (!/^https:\/\/(mail-settings|mail)\.google\.com\/mail\/vf-[A-Za-z0-9_=-]+$/.test(url.href)) return;
    el("confirm").href = url.href;
    el("confirm").hidden = false;
    setStatus("Gmail confirmation received. Continue with step 3.");
    clearTimeout(confirmExpiry);
    confirmExpiry = setTimeout(() => { el("confirm").hidden=true; el("confirm").removeAttribute("href"); },ttl);
  } else if (event.kind === "otp" && /^\d{4,8}$/.test(event.value)) {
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
    const server = new URL(el("server").value);
    const site = new URL(el("site").value);
    const token = el("token").value.trim();
    if (site.protocol !== "https:" || site.username || site.password ||
        !/^[a-f0-9]{64}$/.test(token) || server.username || server.password || server.search || server.hash ||
        server.pathname !== "/" || !(server.protocol === "https:" || server.origin.startsWith("http://127.0.0.1:"))) throw Error();
    origin = site.origin;
    el("site").value = origin;
    el("connect").disabled = true;
    el("stop").disabled = false;
    for (const id of ["site","server","token"]) el(id).disabled = true;
    if (!await api.permissions.request({origins:[server.origin+"/*",origin+"/*"]})) throw Error();
    setStatus("Connecting…");
    const options = {method:"POST",headers:{"Content-Type":"application/json",Authorization:"Bearer "+token},
      credentials:"omit",redirect:"error",cache:"no-store",signal:controller.signal};
    const pair = await crypto.subtle.generateKey({name:"RSA-OAEP",modulusLength:2048,publicExponent:new Uint8Array([1,0,1]),hash:"SHA-256"},false,["wrapKey","unwrapKey"]);
    const spki = await crypto.subtle.exportKey("spki",pair.publicKey);
    const publicKey = btoa(String.fromCharCode(...new Uint8Array(spki)));
    const alias = await fetch(server.origin+"/v1/aliases",{...options,body:JSON.stringify({origin})});
    if (!alias.ok) throw Error();
    const {address} = await alias.json();
    const stream = await fetch(server.origin+"/v1/listen",{...options,body:JSON.stringify({origin,publicKey})});
    if (!stream.ok || controller.signal.aborted) throw Error();
    el("token").value = "";
    el("alias").textContent = address;
    el("copy").hidden = false;
    setStatus("Listening. You can now give this alias to Gmail or use it directly at signup.");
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
    if (!controller.signal.aborted) { reset(); setStatus("Disconnected. Check the server, token, and site, then reconnect before requesting mail."); }
  }
};
window.addEventListener("pagehide",reset);
el("stop").onclick = () => { reset(); setStatus("Disconnected."); };
el("copy").onclick = async () => {
  try { await navigator.clipboard.writeText(el("alias").textContent); setStatus("Alias copied. Listening for mail."); }
  catch { setStatus("Select the alias and copy it manually."); }
};
