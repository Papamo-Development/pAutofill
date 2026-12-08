// Only the extension worker loads this script. The recovery kit is unlocked by pSMS.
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
  async function synchronize(enable=false){
    return navigator.locks.request("authenticator-writes",async()=>{
      const {pair,autofillAccount:a}=await api.storage.session.get(["pair","autofillAccount"]);
      if(!a || a.expires<=Date.now())return "Sign in to Papamo to sync.";
      const pref="authVaultEnabled:"+a.subject;
      if(!enable && !(await api.storage.local.get(pref))[pref])return "";
      if(!pair?.personalKit || pair.subject!==a.subject || pair.server!=="https://na.sms.papamo.dev/free/v1" || pair.key?.length!==32)
        return "Connect this account’s pSMS inbox and unlock its recovery kit in setup.";
      const request=(options={})=>fetch(endpoint,{...options,credentials:"omit",redirect:"error",cache:"no-store",
        headers:{Authorization:"Bearer "+a.token,"Content-Type":"application/json"},signal:AbortSignal.timeout(12000)});
      const key=await vaultKey(pair.key,a.subject);
      const current=await snapshot(a.subject), {all,portable}=current;
      const base=await authenticator.baseline(a.subject);
      for(let attempt=0;attempt<3;attempt++){
        const response=await request();
        if(response.status===403)return "Sync is unavailable for this account on the connected server.";
        if(response.status===401)return "Sign in again to sync.";
        if(!response.ok)throw Error();
        const {revision,ciphertext,items,limit}=await response.json();
        if(limit!==5 && limit!==5000)return "Update the sync server before syncing this version.";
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
          catch {return "Could not unlock the backup. Reconnect with the original pSMS recovery kit.";}
        }
        const merged=await merge(current.local,remote,base);
        if(merged.length+all.length-portable.length>limit)return authenticator.limitMessage(limit);
        const restored=await restore(current,merged);
        const latest=await api.storage.session.get(["pair","autofillAccount"]);
        if(latest.autofillAccount?.token!==a.token || latest.pair?.key!==pair.key || latest.pair?.subject!==a.subject)return "Account changed. Try again.";
        if(!revision || JSON.stringify(merged)!==JSON.stringify(remote)){
          const encrypted=await Promise.all(merged.map(row=>seal(key,[row])));
          const put=await request({method:"PUT",body:JSON.stringify({revision,items:encrypted})});
          if(put.status===413)return "The encrypted vault exceeds the sync size limit.";
          if(put.status===422)return authenticator.limitMessage(limit);
          if(put.status===409)continue;
          if(!put.ok)throw Error();
        }
        await settle(a.subject,current,merged,restored,base);
        if(enable)await api.storage.local.set({[pref]:true});
        return "Synced "+merged.length+" authenticator(s)."+(all.length>portable.length?" "+(all.length-portable.length)+" local-only.":"");
      }
      return "Another device is updating the vault. Try again.";
    });
  }
  return {synchronize,vaultKey,seal,unseal,merge,hashes,validRows,snapshot,restore,settle};
})();
