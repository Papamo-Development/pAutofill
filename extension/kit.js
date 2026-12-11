// The recovery kit in a tab of its own: Firefox closes the toolbar popup when a file chooser
// opens, so the popup sends you here to choose the PDF (see lock-page.js).
const el=id=>document.getElementById(id);
function show(name){for(const id of ["ask","done","elsewhere"])el(id).hidden=id!==name;}
async function route(){
  const page=await pautofillLock.page();
  if(page==="recovery"){show("ask");el("kit").focus();return;}
  show("elsewhere");
  el("elsewhere-text").textContent=page==="unlock"?"pAutofill is locked. Unlock it from the toolbar, then choose your kit again."
    :page==="sign-in"?"Sign in to pAutofill from the toolbar first.":"Your recovery kit is already in use. You can close this tab.";
}
async function finish(){
  show("done");
  setTimeout(()=>window.close(),1500);
}
async function attempt(button,action){
  button.disabled=true;el("error").textContent="";
  try{await action();await finish();}
  catch(why){el("error").textContent=why.message||"Something went wrong. Try again.";}
  finally{button.disabled=false;}
}
el("words-form").onsubmit=event=>{
  event.preventDefault();
  void attempt(el("continue"),async()=>{await pautofillLock.addKey(el("words").value);el("words").value="";});
};
el("kit").onclick=()=>el("kit-file").click();
el("kit-file").onchange=()=>{
  const file=el("kit-file").files[0];
  el("kit-file").value="";
  if(!file)return;
  void attempt(el("kit"),async()=>{
    // Kits are a few kilobytes.
    if(file.size>8<<20)throw Error("This file doesn't look like a pVault recovery kit.");
    await pautofillLock.addKey(new Uint8Array(await file.arrayBuffer()));
  });
};
void route();
