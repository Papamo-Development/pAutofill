(() => {
  if (window.top !== window || globalThis.psmsSuggestionInstalled) return;
  globalThis.psmsSuggestionInstalled=true;
  const api=globalThis.browser ?? chrome;
  let field, host, tip, timer, retry, stream, expiresTimer, generation=0, filling=false;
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
    if (el.value && !/^[A-Za-z0-9]{1,8}$/.test(el.value)) return false;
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
    host.style.setProperty("left",Math.max(4,Math.min(r.left,innerWidth-312))+"px","important");
    // Measure the suggestions, which may hold several; keep them on screen.
    const height=host.getBoundingClientRect().height||46, below=r.bottom+height+12<=innerHeight;
    host.style.setProperty("top",(below?r.bottom+9:Math.max(4,Math.min(r.top-height-9,innerHeight-height-4)))+"px","important");
    // The arrow sits on the edge nearest the field, a little in from the field's left edge.
    if(tip){
      tip.className=below?"tip":"tip up";
      tip.style.left=Math.max(16,Math.min(r.left-host.getBoundingClientRect().left+18,276))+"px";
    }
  }
  // The same panel as the desktop picker: groups under headings, a bar to move between them
  // when there is more than one, and a close button.
  const GROUPS=[
    ["recent","Recent",'<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>'],
    ["totp","Authenticator",'<path d="M12 3 4 6v6c0 5 3.5 8 8 9 4.5-1 8-4 8-9V6z"/><path d="m9 12 2 2 4-4"/>']
  ];
  const PANEL_CSS=`
    :host{all:initial}
    .panel,.tip{--ink:#16181d;--muted:#16181db3;--row:#ffffff8c;--on:#ffffffeb;--ring:#16181d40;--tint:#f4f4f7cc;--veil:#f4f4f799}
    .panel{position:relative;overflow:hidden;
      box-sizing:border-box;width:304px;padding:10px;display:grid;gap:7px;border-radius:16px;border:1px solid var(--ring);
      background:var(--tint);color:var(--ink);font:500 13px system-ui,sans-serif;
      -webkit-backdrop-filter:blur(26px) saturate(1.7);backdrop-filter:blur(26px) saturate(1.7);box-shadow:0 10px 34px #0000003d}
    @media (prefers-color-scheme:dark){.panel,.tip{--ink:#fff;--muted:#ffffffb3;--row:#ffffff14;--on:#ffffff3d;--ring:#ffffff40;--tint:#1c1c20c7;--veil:#1c1c2080}}
    .tip{position:absolute;top:-6px;z-index:1;box-sizing:border-box;width:12px;height:12px;transform:rotate(45deg);
      background:var(--tint);border:1px solid var(--ring);clip-path:polygon(0 0,100% 0,0 100%);
      -webkit-backdrop-filter:blur(26px);backdrop-filter:blur(26px)}
    .tip.up{top:auto;bottom:-6px;clip-path:polygon(100% 100%,0 100%,100% 0)}
    header{display:flex;align-items:center;gap:7px;color:var(--muted);font-size:12.5px}
    header span{flex:1}
    .logo{width:18px;height:18px;border-radius:5px}
    button{all:unset;box-sizing:border-box;cursor:pointer}
    .close,.tab{display:grid;place-items:center;border-radius:50%;color:var(--muted)}
    .close{width:19px;height:19px;background:var(--row)}
    .close:hover,.tab.on{background:var(--on);color:var(--ink)}
    .tab{width:24px;height:24px}
    svg{width:13px;height:13px;fill:none;stroke:currentColor;stroke-width:2;stroke-linecap:round;stroke-linejoin:round}
    .rows{display:grid;gap:5px;max-height:186px;overflow-y:auto;scrollbar-width:thin;scrollbar-color:var(--ring) transparent;
      grid-template-columns:minmax(0,1fr)}
    .barred{padding-bottom:0}
    .barred .rows{max-height:226px;padding-bottom:42px;box-sizing:border-box}
    h2{all:unset;display:block;padding:3px 3px 0;color:var(--muted);font-size:11px}
    .row{display:flex;align-items:center;justify-content:space-between;gap:10px;height:38px;padding:0 11px;border-radius:9px;
      border:1px solid transparent;background:var(--row);color:var(--ink)}
    .row:hover,.row:focus-visible{background:var(--on);border-color:var(--ring)}
    .who{flex:1;min-width:0;overflow:hidden;display:flex;align-items:baseline;gap:6px;white-space:nowrap}
    .who b{flex:none;max-width:65%;font-weight:500;overflow:hidden;text-overflow:ellipsis}
    .who small{min-width:0;color:var(--muted);font-size:11px;overflow:hidden;text-overflow:ellipsis}
    .row strong{font:600 14px system-ui,sans-serif;font-variant-numeric:tabular-nums;white-space:nowrap}
    nav{position:absolute;left:0;right:0;bottom:0;height:36px;padding:0 10px;display:flex;align-items:center;gap:3px;
      border-top:1px solid var(--row);background:var(--veil);
      -webkit-backdrop-filter:blur(14px) saturate(1.6);backdrop-filter:blur(14px) saturate(1.6)}
    .pie{flex:none;width:13px;height:13px;margin-left:7px;border-radius:50%;
      background:conic-gradient(var(--muted) calc(var(--left,1)*1turn),var(--row) 0)}
    .pie.low{background:conic-gradient(#ff6b61 calc(var(--left,1)*1turn),var(--row) 0);animation:blink 1s ease-in-out infinite}
    @keyframes blink{50%{opacity:.25}}
    .code{display:flex;align-items:center}
  `;
  const LOGO='<svg class="logo" viewBox="0 0 24 24" style="stroke:none"><rect width="24" height="24" rx="6" fill="#0d1a12"/><path d="M7 5.5v8h8.5m-3-3.2 3.2 3.2-3.2 3.2" fill="none" stroke="#b9f24a" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>';
  const icon=paths=>'<svg viewBox="0 0 24 24" aria-hidden="true">'+paths+"</svg>";
  // "Recent" is one list, newest first: a code by when it arrived, an authenticator entry by when
  // it was last used on this site. The desktop picker does the same.
  const ago=at=>{
    const minutes=Math.floor((Date.now()-at)/60000);
    return minutes<1 ? "just now" : minutes<60 ? minutes+" min ago" : Math.floor(minutes/60)+" hr ago";
  };
  function describe(option){
    if(option.authenticatorName) return {group:option.recent?"recent":"totp",at:option.recent,name:option.authenticatorName,
      detail:option.recent?"used "+ago(option.recent):"",
      value:option.code.length===6?option.code.slice(0,3)+" "+option.code.slice(3):option.code};
    if(option.offer) return {group:"recent",at:Infinity,name:"Email code",detail:option.inbox ? "To "+option.inbox : location.hostname,value:"Fill"};
    return {group:"recent",at:option.expires-300000,name:option.sender,detail:"Text · "+(option.verified?"for this site · ":"")+ago(option.expires-300000),
      value:option.code.length===6?option.code.slice(0,3)+" "+option.code.slice(3):option.code};
  }
  function display(el,data,onFilled,onExpiry){
    host?.remove(); clearTimeout(expiresTimer);
    host=document.createElement("span");
    host.style.cssText="all:initial!important;position:fixed!important;z-index:2147483647!important";
    const root=host.attachShadow({mode:"closed"});
    const options=[data,...(data.alternatives??[])];
    const style=document.createElement("style"); style.textContent=PANEL_CSS;
    const panel=document.createElement("div"); panel.className="panel";
    // Clicking the panel must not take focus from the field it fills.
    panel.onpointerdown=e=>e.preventDefault();
    const header=document.createElement("header");
    header.innerHTML=LOGO+"<span>pAutofill</span>";
    const close=document.createElement("button");
    close.type="button"; close.className="close"; close.title="Close"; close.innerHTML=icon('<path d="M6 6l12 12M18 6 6 18"/>');
    close.onclick=()=>{dismissed.add(el);clear()};
    header.append(close);
    const rows=document.createElement("div"); rows.className="rows";
    const headings=new Map(), pies=[];
    for(const [group,title] of GROUPS) {
      const members=options.map(option=>[option,describe(option)]).filter(([,shown])=>shown.group===group);
      if(!members.length) continue;
      if(group==="recent") members.sort((a,b)=>b[1].at-a[1].at);
      const heading=document.createElement("h2"); heading.textContent=title;
      headings.set(group,heading); rows.append(heading);
      for(const [option,shown] of members) {
        const button=document.createElement("button");
        button.type="button"; button.className="row";
        const who=document.createElement("span"),name=document.createElement("b"),value=document.createElement("strong");
        who.className="who"; name.textContent=shown.name; who.append(name);
        if(shown.detail){const detail=document.createElement("small");detail.textContent=shown.detail;who.append(detail)}
        value.textContent=shown.value;
        const code=document.createElement("span"); code.className="code"; code.append(value);
        // Authenticator codes show how long they have left, as the desktop picker does.
        if(option.authenticatorName && option.period){
          const pie=document.createElement("i"); pie.className="pie"; code.append(pie);
          pies.push([pie,option]);
        }
        button.append(who,code);
        button.onclick=async e=>{
          if(!e.isTrusted || Date.now()>=option.expires || !el.isConnected || !eligible(el) || document.visibilityState!=="visible"){clear();return}
          const choice=option.offer ? await api.runtime.sendMessage({type:"email:accept",offer:option.offer}).catch(()=>null) : option;
          if (!choice?.code || choice.expires<=Date.now() || !el.isConnected || !eligible(el) || document.visibilityState!=="visible") {clear();return;}
          clear();
          await fill(el,choice.code);
          if (onFilled && el.value===choice.code) await onFilled();
        };
        rows.append(button);
      }
    }
    panel.append(header,rows);
    // With a single group there is nothing to move between, so the bar is left out.
    if(headings.size>1) {
      const bar=document.createElement("nav"),tabs=new Map();
      for(const [group,title,paths] of GROUPS) {
        const heading=headings.get(group); if(!heading) continue;
        const tab=document.createElement("button");
        tab.type="button"; tab.className="tab"; tab.title=title; tab.innerHTML=icon(paths);
        tab.onclick=()=>{rows.scrollTop=heading.offsetTop-rows.offsetTop};
        tabs.set(group,tab); bar.append(tab);
      }
      // Mark the group at the top of what is showing; at the very bottom, the last one.
      const mark=()=>{
        const top=rows.scrollTop+rows.offsetTop+4, atEnd=rows.scrollTop>0 && rows.scrollTop+rows.clientHeight>=rows.scrollHeight-1;
        let current=[...headings.keys()][0];
        for(const [group,heading] of headings) if(atEnd || heading.offsetTop<=top) current=group;
        for(const [group,tab] of tabs) tab.classList.toggle("on",group===current);
      };
      rows.addEventListener("scroll",mark,{passive:true});
      // The bar floats over the bottom of the list, frosting the rows that pass under it.
      panel.classList.add("barred");
      panel.append(bar); queueMicrotask(mark);
    }
    tip=document.createElement("div"); tip.className="tip";
    root.append(style,tip,panel);
    // The circles empty smoothly, and turn red and blink for the last five seconds.
    const shown=host, sweep=()=>{
      if(host!==shown) return;
      for(const [pie,option] of pies){
        const left=Math.max(0,option.expires-Date.now())/1000;
        pie.style.setProperty("--left",Math.min(1,left/option.period));
        pie.classList.toggle("low",left<5);
      }
      requestAnimationFrame(sweep);
    };
    if(pies.length) requestAnimationFrame(sweep);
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
