// The lock screen: the toolbar popup while pAutofill is locked, and where pages that show codes
// send you until it is unlocked (?next=page.html).
const api=globalThis.browser??chrome;
const el=id=>document.getElementById(id);
const next=new URLSearchParams(location.search).get("next");
// Only this extension's own pages.
const target=["popup.html","setup.html","email.html"].includes(next?.split("?")[0]) ? next : "popup.html";
pautofillLock.who().then(id=>{
  if(id)el("unlock-who").textContent="Enter the Papamo password for "+id.username+" to see your codes.";
});
pautofillLock.isLocked().then(locked=>{if(!locked)location.replace(target);});
el("unlock-form").onsubmit=async event=>{
  event.preventDefault();
  const field=el("unlock-password"), button=el("unlock");
  if(!field.value)return;
  button.disabled=true;el("unlock-error").textContent="";
  try{
    await pautofillLock.unlock(field.value);
    field.value="";
    location.replace(target);
  }catch(error){
    el("unlock-error").textContent=error.message;
    field.select();
  }finally{button.disabled=false;}
};
el("sign-in-again").onclick=async()=>{
  await api.runtime.sendMessage({type:"ui:open-tab",url:api.runtime.getURL("setup.html")}).catch(()=>{});
  window.close();
};
