(() => {
  if (window.top !== window || globalThis.psmsSuggestionInstalled) return;
  globalThis.psmsSuggestionInstalled=true;
  const api=globalThis.browser ?? chrome;
  let field, host, timer, retry, stream, expiresTimer, generation=0, filling=false;
  function clear(){
    generation++; clearInterval(timer); clearTimeout(retry); clearTimeout(expiresTimer); stream?.disconnect(); stream=null;
    host?.remove(); host=null; field=null;
  }
  const TEXTLIKE=["text","number","tel","password"];
  // One box per digit: limited to one character, or unlimited but too narrow for more.
  const single=i=>TEXTLIKE.includes(i.type) && (i.maxLength===1 || (i.maxLength<0 && i.offsetWidth>0 && i.offsetWidth<=64));
  // The 4-8 single-character boxes around this one.
  function boxes(el){
    if(!(el instanceof HTMLInputElement) || !single(el)) return null;
    let scope=el.parentElement;
    for(let up=0; scope && up<4; up++, scope=scope.parentElement){
      const group=[...scope.querySelectorAll("input")].filter(i=>single(i) && !i.disabled);
      if(group.length>=4) return group.length<=8 ? group : null;
    }
    return null;
  }
  // A box asking for a texted code: marked as one (autocomplete="one-time-code"), labelled like
  // one, a short numeric box, or a row of one-digit boxes. Promo, gift and postal codes are not.
  function eligible(el){
    if (!(el instanceof HTMLInputElement) || el.disabled || el.readOnly || !TEXTLIKE.includes(el.type)) return false;
    if (el.value && !/^\d{1,8}$/.test(el.value)) return false;
    if (el.autocomplete.split(/\s+/).includes("one-time-code")) return true;
    if (el.value && el.type==="password") return false;
    const label=[el.name,el.id,el.placeholder,el.getAttribute("aria-label"),el.getAttribute("aria-labelledby")&&document.getElementById(el.getAttribute("aria-labelledby"))?.textContent,...[...(el.labels??[])].map(l=>l.textContent)].join(" ");
    if (/promo|coupon|discount|gift|voucher|referral|invite|zip|postal|postcode|country|area|captcha|search|card|cvv|cvc/i.test(label)) return false;
    if (boxes(el)) return true;
    if (/\botp\b|one[-_ ]?time|verif\w*|security[-_ ]?code|auth\w*[-_ ]?code|passcode|\b2fa\b|\bmfa\b|\bpin\b|sms[-_ ]?code|\bcode\b/i.test(label)) return true;
    return !el.value && el.inputMode==="numeric" && el.maxLength>=4 && el.maxLength<=8;
  }
  const pause=()=>new Promise(done=>setTimeout(done,30));
  const setValue=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,"value").set;
  // One keystroke, with the events a real key press sends, so pages that listen for keys follow along.
  function press(box,digit,value){
    box.focus();
    // A page that cancels the key has put the digit in itself.
    if(box.dispatchEvent(new KeyboardEvent("keydown",{key:digit,bubbles:true,cancelable:true}))
      && box.dispatchEvent(new InputEvent("beforeinput",{data:digit,inputType:"insertText",bubbles:true,cancelable:true}))){
      setValue.call(box,value);
      box.dispatchEvent(new InputEvent("input",{data:digit,inputType:"insertText",bubbles:true}));
    }
    box.dispatchEvent(new KeyboardEvent("keyup",{key:digit,bubbles:true}));
  }
  function whole(box,value){
    setValue.call(box,value);
    box.dispatchEvent(new Event("input",{bubbles:true}));box.dispatchEvent(new Event("change",{bubbles:true}));
  }
  const digits=text=>text.replace(/\D/g,"");
  // Types the code one digit at a time. Pages that redraw their boxes after every digit, or keep
  // one character per keystroke, lose all but one digit when the whole code arrives at once.
  async function fill(el,code){
    filling=true;
    try{
      let group=boxes(el);
      // Filled once: don't offer the same field again unless it is focused by hand.
      for(const box of group ?? [el]) dismissed.add(box);
      if(group && group.length===code.length){
        for(let i=0;i<code.length;i++){
          if(!group[i]?.isConnected) group=boxes(document.activeElement);
          if(!group || group.length!==code.length) break;
          press(group[i],code[i],code[i]);
          await pause();
        }
        group=group?.every(box=>box.isConnected) ? group : boxes(document.activeElement);
        if(group && group.map(box=>box.value).join("")!==code){
          // Last resort: most code boxes spread a pasted code across themselves.
          for(const box of group) if(box.value) whole(box,"");
          const data=new DataTransfer(); data.setData("text/plain",code);
          group[0].focus();
          group[0].dispatchEvent(new ClipboardEvent("paste",{clipboardData:data,bubbles:true,cancelable:true}));
          await pause();
        }
        (group?.at(-1) ?? el).focus();
        return;
      }
      // One field, or boxes the page moves between itself: type it, following the page's focus.
      el.focus();
      if(el.value){
        whole(el,code);
        return;
      }
      for(const digit of code){
        const active=document.activeElement;
        const box=active instanceof HTMLInputElement && TEXTLIKE.includes(active.type) ? active : el;
        press(box,digit,box.maxLength===1?digit:box.value+digit);
        await pause();
      }
      if(el.isConnected) el.dispatchEvent(new Event("change",{bubbles:true}));
      // Then put the cursor there, so pressing Return submits the code.
      if(el.isConnected && !boxes(el)) el.focus();
    } finally { setTimeout(()=>{filling=false},100) }
  }
  function position(){
    if(!host || !field) return;
    const r=field.getBoundingClientRect();
    if(!r.width || !r.height || r.bottom<0 || r.top>innerHeight){
      if (isSetupPage) host.style.setProperty("display","none","important");
      else clear();
      return;
    }
    host.style.removeProperty("display");
    host.style.setProperty("left",Math.max(4,Math.min(r.left,innerWidth-178))+"px","important");
    host.style.setProperty("top",(r.bottom+54<=innerHeight?r.bottom+5:Math.max(4,r.top-51))+"px","important");
  }
  function display(el,data,onFilled,onExpiry){
    host?.remove(); clearTimeout(expiresTimer);
    host=document.createElement("span");
    host.style.cssText="all:initial!important;position:fixed!important;z-index:2147483647!important";
    const root=host.attachShadow({mode:"closed"});
    const options=[data,...(data.alternatives??[])];
    for(const option of options) {
    const button=document.createElement("button");
    button.type="button";
    button.style.cssText="display:grid;gap:2px;min-width:144px;max-width:250px;padding:6px 14px;border:1px solid #c4c5cb;border-radius:9px;background:#f7f6fb;color:#202126;box-shadow:0 3px 12px #1414222b;font:500 12px system-ui;cursor:pointer";
    if(matchMedia("(prefers-color-scheme: dark)").matches){button.style.background="#34363d";button.style.color="#f5f5f7";button.style.borderColor="#555861"}
    const caption=document.createElement("span");
    caption.textContent=option.authenticatorName?"Authenticator · "+option.authenticatorName:option.offer?"Email code received":(option.verified?"Autofill from ":"Code from ")+option.sender;
    const code=document.createElement("strong");
    code.textContent=option.offer && !option.authenticatorName?"Fill on "+location.hostname:option.code.length===6?option.code.slice(0,3)+" "+option.code.slice(3):option.code;
    code.style.cssText="font:600 17px system-ui;font-variant-numeric:tabular-nums";
    button.append(caption,code);
    button.onpointerdown=e=>e.preventDefault();
    button.onclick=async e=>{
      if(!e.isTrusted || Date.now()>=option.expires || !el.isConnected || !eligible(el) || document.visibilityState!=="visible"){clear();return}
      const choice=option.offer ? await api.runtime.sendMessage({type:"email:accept",offer:option.offer}).catch(()=>null) : option;
      if (!choice?.code || choice.expires<=Date.now() || !el.isConnected || !eligible(el) || document.visibilityState!=="visible") {clear();return;}
      clear();
      await fill(el,choice.code);
      if (onFilled && el.value===choice.code) await onFilled();
    };
    root.append(button);
    }
    document.documentElement.append(host);position();
    const expires=Math.min(...options.map(option=>option.expires));
    expiresTimer=setTimeout(()=>{
      if(!onExpiry){clear();return;}
      host?.remove();host=null;
      void onExpiry();
    },Math.max(0,expires-Date.now()));
  }
  const dismissed=new WeakSet();
  const isSetupPage = location.href.split(/[?#]/)[0] === api.runtime.getURL("setup.html");
  if (isSetupPage) {
    window.setupAutofill = {
      clear,
      show(el, data, onFilled) {
        clear();
        field=el;
        el.value="";
        display(el,data,onFilled);
      }
    };
    document.addEventListener("visibilitychange",position);
    window.addEventListener("scroll",position,true);
    window.addEventListener("resize",position);
    return;
  }
  let refreshEmail;
  api.runtime.onMessage.addListener(msg=>{if(msg?.type==="site:disabled")clear();if(msg?.type==="email:refresh")refreshEmail?.()});
  function focus(el){
    if(el===host || filling)return;
    clear();
    if(!eligible(el)||document.visibilityState!=="visible")return;
    field=el; const current=generation;
    let fetching=false, dirty=false;
    async function check(){
      if (current !== generation) return;
      if (fetching) { dirty=true; return; }
      if(!el.isConnected || !eligible(el) || document.visibilityState!=="visible"){if(current===generation)clear();return}
      try{
        fetching=true;
        const data=await api.runtime.sendMessage({type:"psms:suggest"});
        if(current!==generation)return;
        if(data && data.expires>Date.now())display(el,data,undefined,check);else{host?.remove();host=null}
      }catch{if(current===generation)clear()} finally {fetching=false; if(dirty && current===generation){dirty=false;void check()}}
    }
    function poll() {
      clearInterval(timer);
      timer=setInterval(check,4000);
    }
    function subscribe() {
      if(current!==generation)return;
      try {
        const port=api.runtime.connect({name:"psms:arrivals"});
        stream=port;
        port.onMessage.addListener(event=>{
          if(current!==generation)return;
          if(event.type==="ready")clearInterval(timer);
          if(event.type==="ready" || event.type==="arrival")void check();
        });
        port.onDisconnect.addListener(()=>{
          void api.runtime.lastError;
          if(current!==generation)return;
          stream=null; poll(); void check();
          retry=setTimeout(subscribe,60000);
        });
      } catch { if(current===generation)retry=setTimeout(subscribe,60000); }
    }
    refreshEmail=check;
    void check(); poll(); subscribe();
  }

  const visible=el=>{const r=el.getBoundingClientRect();return r.width>0 && r.height>0 && r.bottom>0 && r.top<innerHeight && getComputedStyle(el).visibility!=="hidden"};
  // No click needed: show the suggestion under the first code field on screen.
  function scan(){
    if(host || field || filling || document.visibilityState!=="visible") return;
    const fields=[...document.querySelectorAll("input")].filter(el=>!dismissed.has(el) && eligible(el) && visible(el));
    const pick=fields.find(el=>el.autocomplete.includes("one-time-code")) ?? fields[0];
    if(pick) focus(pick);
  }
  let scanTimer;
  const later=()=>{clearTimeout(scanTimer);scanTimer=setTimeout(scan,400)};
  new MutationObserver(later).observe(document.documentElement,{childList:true,subtree:true});
  document.addEventListener("focusin",e=>{if(e.target===host || filling)return;dismissed.delete(e.target);if(eligible(e.target) && e.target!==field)focus(e.target)},true);
  document.addEventListener("visibilitychange",()=>{if(document.visibilityState==="visible")later();else clear()});
  document.addEventListener("input",e=>{
    if(filling)return;
    if(e.target===field){dismissed.add(field);clear();}
    if(e.target===document.activeElement && !e.target.value && eligible(e.target)){
      dismissed.delete(e.target);focus(e.target);
    }
  },true);
  document.addEventListener("click",e=>{
    if(!filling && eligible(e.target) && e.target!==field){
      dismissed.delete(e.target);focus(e.target);
    }
  },true);
  document.addEventListener("keydown",e=>{if(e.key==="Escape" && field){dismissed.add(field);clear()}},true);
  window.addEventListener("pagehide",clear);
  window.addEventListener("resize",position);
  window.addEventListener("scroll",()=>{position();later()},true);
  if(eligible(document.activeElement))focus(document.activeElement);
  later();
})();
