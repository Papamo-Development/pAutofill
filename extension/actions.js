// Keep the original gesture for browser permission prompts and clipboard actions.
async function busyAction(control, action) {
  if (control.hasAttribute("aria-busy")) return;
  control.setAttribute("aria-busy","true");
  try { await action(); }
  finally { control.removeAttribute("aria-busy"); }
}
function loadingButton(id) {
  const control=document.getElementById(id);
  const click=control.onclick;
  control.onclick=event=>busyAction(control,()=>click.call(control,event));
}
document.addEventListener("click",event=>{
  const link=event.target.closest?.('a[target="_blank"][href]');
  if (!link || event.defaultPrevented || event.button!==0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  const url=link.href;
  void busyAction(link,async()=>{
    const api=globalThis.browser??chrome;
    if(await api.runtime.sendMessage({type:"ui:open-tab",url})) {
      link.dispatchEvent(new Event("destination-opened"));
    } else throw Error();
  }).catch(()=>{const status=document.getElementById("status");if(status)status.textContent="Could not open the tab. Try again.";});
});
