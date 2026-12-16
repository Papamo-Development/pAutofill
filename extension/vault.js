// Only the extension worker loads this script. The recovery kit is unlocked by pVault.
const authVault = (() => {
  const endpoint="https://autofill.papamo.dev/v1/authenticator-vault?format=2";
  const encoder=new TextEncoder();
  async function vaultKey(raw,subject){
    const material=await crypto.subtle.importKey("raw",encoder.encode(raw),"HKDF",false,["deriveKey"]);
    return crypto.subtle.deriveKey({name:"HKDF",hash:"SHA-256",salt:encoder.encode(subject),
      info:encoder.encode("papamo/pautofill/authenticator-vault/v1")},material,
      {name:"AES-GCM",length:256},false,["encrypt","decrypt"]);
  }
  async function seal(key,entries){
    const iv=crypto.getRandomValues(new Uint8Array(12));
    const ciphertext=new Uint8Array(await crypto.subtle.encrypt({name:"AES-GCM",iv},key,encoder.encode(JSON.stringify({version:1,entries}))));
    const bytes=new Uint8Array(12+ciphertext.length); bytes.set(iv);bytes.set(ciphertext,12);
    let binary="";
    for(let i=0;i<bytes.length;i+=8192)binary+=String.fromCharCode(...bytes.subarray(i,i+8192));
    return btoa(binary);
  }
  async function unseal(key,payload){
    const bytes=Uint8Array.from(atob(payload),c=>c.charCodeAt(0));
    const text=await crypto.subtle.decrypt({name:"AES-GCM",iv:bytes.slice(0,12)},key,bytes.slice(12));
    const data=JSON.parse(new TextDecoder().decode(text));
    if(data.version!==1)throw Error();
    return validRows(data.entries);
  }
  // Rows from the vault or the desktop app: unique IDs, a link, and canonical HTTPS origins.
  function validRows(rows){
    if(!Array.isArray(rows))throw Error();
    const ids=new Set();
    for(const row of rows){
      if(!/^[a-f0-9-]{36}$/.test(row?.id) || ids.has(row.id) || typeof row.uri!=="string" ||
         !Array.isArray(row.sites) || row.sites.some(site=>typeof site!=="string" || authenticator.origin(site)!==site))throw Error();
      ids.add(row.id);
    }
    return rows;
  }
  async function hash(row){
    const bytes=await crypto.subtle.digest("SHA-256",encoder.encode(JSON.stringify([row.uri,row.sites])));
    return Array.from(new Uint8Array(bytes),b=>b.toString(16).padStart(2,"0")).join("");
  }
  async function hashes(rows){
    return Object.fromEntries(await Promise.all(rows.map(async row=>[row.id,await hash(row)])));
  }
  // Three-way merge: retain independent edits and additions, propagate deletions,
  // and keep both versions if two devices edit one account differently.
  async function merge(local,remote,base){
    const ours=await hashes(local), theirs=await hashes(remote);
    const result=new Map(remote.map(row=>[row.id,row]));
    for(const row of local){
      const id=row.id;
      if(ours[id]===base[id] || ours[id]===theirs[id])continue;
      if(theirs[id] && theirs[id]!==base[id]){
        // A stable conflict ID makes a retry safe after an interrupted upload.
        const hex=await hash({uri:id,sites:[ours[id]]});
        const fork=[hex.slice(0,8),hex.slice(8,12),hex.slice(12,16),hex.slice(16,20),hex.slice(20,32)].join("-");
        result.set(fork,{...row,id:fork});
      }else result.set(id,row);
    }
    for(const id of Object.keys(base))if(!ours[id] && theirs[id]===base[id])result.delete(id);
    return [...result.values()];
  }
  // The cloud vault and the desktop app bridge share these steps; each keeps its own baseline.
  async function snapshot(owner){
    const all=await authenticator.list(owner), portable=all.filter(e=>e.key.extractable);
    const local=await Promise.all(portable.map(async entry=>({id:entry.id,uri:await portableTotpUri(entry),sites:entry.sites})));
    return {all,portable,local};
  }
  // Unchanged rows keep their stored key; new or edited rows are imported as exportable.
  async function restore({portable,local},merged){
    const lookup=new Map(local.map((row,i)=>[row.id,{row,entry:portable[i]}]));
    return Promise.all(merged.map(async row=>{
      const cached=lookup.get(row.id);
      const entry=cached?.row.uri===row.uri ? cached.entry : await authenticator.parse(row.uri,true);
      return {...entry,id:row.id,sites:row.sites};
    }));
  }
  // Store the merged rows and the new baseline. Returns true if the entries changed here.
  async function settle(owner,{portable,local},merged,restored,base,baseKey=owner){
    const nextBase=await hashes(merged);
    const changed=JSON.stringify(local)!==JSON.stringify(merged);
    if(JSON.stringify(base)!==JSON.stringify(nextBase) || changed)
      await authenticator.applySync(owner,portable,restored,nextBase,baseKey);
    return changed;
  }
  // A self-hosted pVault keeps its vault at <server>/authenticator-vault, sealed with this salt in
  // place of an account.
  const selfHostedSalt="psms";
  function selfHostedEndpoint(server){
    return server.replace(/\/+$/,"")+"/authenticator-vault?format=2";
  }
  // Where this browser's authenticators sync: Papamo's vault for a signed-in account, or the
  // connected self-hosted pVault server for the device's own ("local") authenticators.
  async function target(){
    const {pair,autofillAccount:a}=await api.storage.session.get(["pair","autofillAccount"]);
    if(a && a.expires>Date.now()){
      if(!pair?.personalKit || pair.subject!==a.subject || pair.server!=="https://na.sms.papamo.dev/free/v1" || (pair.key?.length!==32 && !/^[0-9a-f]{64}$/.test(pair.key)))
        return "Connect this account’s pSMS inbox and unlock its recovery kit in setup.";
      return {owner:a.subject,salt:a.subject,pairKey:pair.key,url:endpoint,token:a.token,
        same:latest=>latest.autofillAccount?.token===a.token && latest.pair?.key===pair.key && latest.pair?.subject===a.subject,
        plan:limit=>limit===5 || limit===5000, over:authenticator.limitMessage};
    }
    if(pair?.token && !pair.subject && (pair.key?.length===32 || /^[0-9a-f]{64}$/.test(pair.key)) && /^https?:\/\//.test(pair.server??""))
      return {owner:"local",salt:selfHostedSalt,pairKey:pair.key,url:selfHostedEndpoint(pair.server),token:pair.token,selfHosted:true,
        same:latest=>!latest.autofillAccount && latest.pair?.token===pair.token && latest.pair?.key===pair.key && latest.pair?.server===pair.server,
        plan:limit=>Number.isSafeInteger(limit) && limit>0,
        over:limit=>"Your pSMS server holds up to "+limit.toLocaleString("en-US")+" authenticators. Remove one before adding more."};
    return "Sign in to Papamo, or connect your own pSMS server, to sync.";
  }
  // A signed-in Papamo account always syncs, and so does a connected self-hosted pVault.
  async function synchronize(){
    return navigator.locks.request("authenticator-writes",async()=>{
      const to=await target();
      if(typeof to==="string")return to;
      const writer = !to.selfHosted && to.pairKey.length === 64
        ? Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", encoder.encode("pVault/authenticator-writer/v2:"+to.pairKey))), b=>b.toString(16).padStart(2,"0")).join("") : null;
      const request=(options={})=>fetch(to.url,{...options,credentials:"omit",redirect:"error",cache:"no-store",
        headers:{Authorization:"Bearer "+to.token,"Content-Type":"application/json",...(writer && options.method==="PUT" ? {"x-pvault-writer":writer} : {})},signal:AbortSignal.timeout(12000)});
      const key=await vaultKey(to.pairKey,to.salt);
      const current=await snapshot(to.owner), {all,portable}=current;
      const base=await authenticator.baseline(to.owner);
      for(let attempt=0;attempt<3;attempt++){
        const response=await request();
        if(to.selfHosted && response.status===404)return "Update your pSMS server to sync authenticators.";
        if(to.selfHosted && response.status===401)return "Your pSMS browser token was refused. Reconnect your server.";
        if(response.status===403)return "Sync is unavailable for this account on the connected server.";
        if(response.status===401)return "Sign in again to sync.";
        if(!response.ok)throw Error();
        const {revision,ciphertext,items,limit}=await response.json();
        if(!to.plan(limit))return "Update the sync server before syncing this version.";
        let remote=[];
        if(revision || ciphertext){
          try {
            if(items){
              remote=(await Promise.all(items.map(async item=>{
                const rows=await unseal(key,item);
                if(rows.length!==1)throw Error();
                return rows[0];
              })));
              if(new Set(remote.map(row=>row.id)).size!==remote.length)throw Error();
            }else remote=await unseal(key,ciphertext);
          }
          catch {return "Could not unlock the backup. Reconnect with the current pVault recovery kit.";}
        }
        const merged=await merge(current.local,remote,base);
        if(merged.length+all.length-portable.length>limit)return to.over(limit);
        const restored=await restore(current,merged);
        if(!to.same(await api.storage.session.get(["pair","autofillAccount"])))return "Account changed. Try again.";
        if(!revision || JSON.stringify(merged)!==JSON.stringify(remote)){
          const encrypted=await Promise.all(merged.map(row=>seal(key,[row])));
          const put=await request({method:"PUT",body:JSON.stringify({revision,items:encrypted})});
          if(put.status===412)return "Reconnect with the current pVault recovery kit.";
          if(put.status===423)return "Recovery kit migration is in progress. Try again after it finishes.";
          if(put.status===413)return "The encrypted vault exceeds the sync size limit.";
          if(put.status===422)return to.over(limit);
          if(put.status===409)continue;
          if(!put.ok)throw Error();
        }
        await settle(to.owner,current,merged,restored,base);
        return "Synced "+merged.length+" authenticator(s)."+(all.length>portable.length?" "+(all.length-portable.length)+" local-only.":"");
      }
      return "Another device is updating the vault. Try again.";
    });
  }
  return {synchronize,target,selfHostedEndpoint,vaultKey,seal,unseal,merge,hashes,validRows,snapshot,restore,settle};
})();
