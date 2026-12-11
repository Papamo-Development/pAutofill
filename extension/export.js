// Exporting authenticators: which accounts, and as setup links or a spreadsheet.
// totp.js reaches the browser through this page's `api`, as it does in the popup.
const api=globalThis.browser??chrome;
const el=id=>document.getElementById(id);
let owner=null, portable=[];
function show(name){for(const id of ["choose","done","empty"])el(id).hidden=id!==name;}
const chosen=()=>[...el("accounts").querySelectorAll("input:checked")].map(input=>portable[Number(input.value)]);
function update(){
  const boxes=[...el("accounts").querySelectorAll("input")], ticked=boxes.filter(box=>box.checked).length;
  el("all").checked=ticked===boxes.length;
  el("all").indeterminate=ticked>0 && ticked<boxes.length;
  el("count").textContent=ticked+" of "+boxes.length;
  el("export").disabled=!ticked;
  el("export").textContent=ticked===1?"Export 1 account":"Export "+ticked+" accounts";
}
async function load(){
  if(await pautofillLock.page()){
    show("empty");el("empty-text").textContent="Unlock pAutofill from the toolbar, then choose Export authenticators again.";return;
  }
  ({owner}=await authenticator.owner());
  const entries=owner?await authenticator.list(owner):[];
  portable=entries.filter(entry=>entry.key.extractable).sort((a,b)=>a.name.localeCompare(b.name));
  if(!portable.length){
    show("empty");
    el("empty-text").textContent=entries.length?"These accounts were saved without export access. Add them again from their original setup keys with export turned on."
      :"Add an authenticator in pAutofill first.";
    return;
  }
  el("accounts").replaceChildren(...portable.map((entry,index)=>{
    const item=document.createElement("li"), label=document.createElement("label"), box=document.createElement("input"), name=document.createElement("span");
    label.className="check";box.type="checkbox";box.value=String(index);box.checked=true;box.onchange=update;
    name.textContent=entry.name;label.append(box,name);item.append(label);return item;
  }));
  const locked=entries.length-portable.length;
  el("locked-note").hidden=!locked;
  el("locked-note").textContent=locked===1?"1 account was saved without export access and is not listed."
    :locked+" accounts were saved without export access and are not listed.";
  show("choose");update();
}
el("all").onchange=()=>{for(const box of el("accounts").querySelectorAll("input"))box.checked=el("all").checked;update();};
// A CSV field, quoted when it holds a comma, a quote or a line break.
const field=value=>/[",\r\n]/.test(value)?'"'+value.replace(/"/g,'""')+'"':value;
el("export-form").onsubmit=async event=>{
  event.preventDefault();
  const accounts=chosen(), format=new FormData(el("export-form")).get("format");
  if(!accounts.length)return;
  el("status").textContent="";
  try{
    if((await authenticator.owner()).owner!==owner)throw Error("Account changed. Open export again.");
    const links=await Promise.all(accounts.map(portableTotpUri));
    const text=format==="csv"
      ? "name,login_totp\n"+accounts.map((entry,i)=>field(entry.name)+","+field(links[i])).join("\n")+"\n"
      : links.join("\n")+"\n";
    const name="pautofill-authenticators."+format;
    const file=new Blob([text],{type:format==="csv"?"text/csv":"text/plain"});
    const link=document.createElement("a"), url=URL.createObjectURL(file);
    link.href=url;link.download=name;link.click();
    setTimeout(()=>URL.revokeObjectURL(url),30000);
    el("done-text").textContent=(accounts.length===1?"1 account":accounts.length+" accounts")+" saved to "+name+" in your downloads.";
    show("done");
  }catch(why){el("status").textContent=why.message||"Could not export. Try again.";}
};
el("again").onclick=()=>show("choose");
void load();
