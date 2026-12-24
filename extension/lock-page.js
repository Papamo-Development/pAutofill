// The pages shown instead of the codes, with no tabs: signing in, unlocking, and the recovery kit.
// The toolbar opens this while one is needed, and pages that show codes send you here
// (?next=page.html) until it is done.
const api=globalThis.browser??chrome;
const el=id=>document.getElementById(id);
const next=new URLSearchParams(location.search).get("next");
// Only this extension's own pages.
const target=["popup.html","setup.html","email.html"].includes(next?.split("?")[0]) ? next : "popup.html";
const forms={"sign-in":el("sign-in"),"unlock":el("unlock"),"recovery":el("recovery")};
async function route(){
  const page=await pautofillLock.page();
  if(!page){location.replace(target);return;}
  for(const [name,form] of Object.entries(forms))form.hidden=name!==page;
  if(page==="sign-in"){
    const {lastUsername}=await api.storage.local.get("lastUsername");
    if(lastUsername && !el("username").value)el("username").value=lastUsername;
    (el("username").value?el("password"):el("username")).focus();
  }else if(page==="unlock"){
    const id=await pautofillLock.who();
    el("unlock-password").placeholder=id?"Password for "+id.username:"Password";
    el("unlock-password").focus();
  }else{
    const {recoveryError}=await api.storage.session.get("recoveryError");
    if(recoveryError){
      el("recovery-error").textContent=recoveryError;
      await api.storage.session.remove("recoveryError");
    }
    el("words").focus();
  }
}
// Runs a form's action with its button busy, and shows what went wrong under the fields.
function act(form,button,error,action){
  form.onsubmit=async event=>{
    event.preventDefault();
    el(button).disabled=true;el(error).textContent="";
    try{await action();await route();}
    catch(why){el(error).textContent=why.message||"Something went wrong. Try again.";}
    finally{el(button).disabled=false;}
  };
}
act(forms["sign-in"],"sign-in-button","sign-in-error",async()=>{
  // Firefox asks for site access separately from installing.
  if(!await api.permissions.request({origins:["https://www.papamo.dev/*","https://autofill.papamo.dev/*","https://na.sms.papamo.dev/*"]}))
    throw Error("pAutofill needs access to papamo.dev to sign in.");
  el("sign-in-button").textContent="Signing in…";
  try{await pautofillLock.signIn(el("username").value,el("password").value);}
  finally{el("sign-in-button").textContent="Sign in";}
  el("password").value="";
});
act(forms.unlock,"unlock-button","unlock-error",async()=>{
  el("unlock-button").textContent="Checking…";
  try{await pautofillLock.unlock(el("unlock-password").value);}
  finally{el("unlock-button").textContent="Unlock";}
  el("unlock-password").value="";
});
act(forms.recovery,"recovery-button","recovery-error",async()=>{
  await pautofillLock.addKey(el("words").value);
  el("words").value="";
});
// Firefox closes its toolbar popup when a file chooser opens, taking the chooser with it, so
// there the kit is chosen on a page of its own in a tab (kit.html).
const inPopup=()=>api.extension?.getViews?.({type:"popup"})?.includes(window) ?? !location.search;
if(!inPopup())document.body.classList.add("own-page");
const firefox=typeof api.runtime.getBrowserInfo==="function";
el("kit").onclick=async()=>{
  if(firefox && inPopup()){
    await api.tabs.create({url:api.runtime.getURL("kit.html")});
    window.close();
    return;
  }
  el("kit-file").click();
};
el("kit-file").onchange=async()=>{
  const file=el("kit-file").files[0];
  el("kit-file").value="";
  if(!file)return;
  el("kit").disabled=true;el("recovery-error").textContent="";
  try{
    // Kits are a few kilobytes.
    if(file.size>8<<20)throw Error("This file doesn't look like a pVault recovery kit.");
    await pautofillLock.addKey(new Uint8Array(await file.arrayBuffer()));
    await route();
  }catch(why){el("recovery-error").textContent=why.message||"The file could not be opened.";}
  finally{el("kit").disabled=false;}
};
el("log-out").onclick=async()=>{await pautofillLock.forget();el("unlock-password").value="";await route();};
el("skip").onclick=async()=>{
  const {autofillAccount}=await api.storage.session.get("autofillAccount");
  await api.storage.session.set({recoverySkipped:autofillAccount?.subject??true});
  await route();
};
// A self-hosted pVault connects from the popup's own form.
el("own-server").onclick=()=>location.replace("popup.html?self=1");
void route();
