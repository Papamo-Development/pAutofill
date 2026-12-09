class AuthenticatorInputError extends Error {}
const authenticator = (() => {
  let database;
  function open() {
    if (!database) database=new Promise((resolve,reject)=>{
      const req=indexedDB.open("pautofill-authenticator",2);
      req.onupgradeneeded=event=>{
        if(event.oldVersion<1)req.result.createObjectStore("accounts",{keyPath:"id"}).createIndex("owner","owner");
        if(event.oldVersion<2)req.result.createObjectStore("sync",{keyPath:"owner"});
      };
      req.onsuccess=()=>{req.result.onversionchange=()=>{req.result.close();database=undefined;};resolve(req.result);};
      req.onerror=()=>{database=null;reject(req.error);};
    });
    return database;
  }
  async function run(mode, operation) {
    const db=await open();
    return new Promise((resolve,reject)=>{
      const tx=db.transaction("accounts",mode);
      const req=operation(tx.objectStore("accounts"));
      tx.oncomplete=()=>resolve(req.result);
      tx.onabort=()=>reject(tx.error);
    });
  }
  function origin(input) {
    const trimmed=input.trim();
    let url;
    try { url=new URL(trimmed.includes("://")?trimmed:"https://"+trimmed); }
    catch { throw new AuthenticatorInputError("Enter a valid linked site, such as example.com."); }
    if(url.protocol!=="https:" || url.username || url.password || url.pathname!=="/" || url.search || url.hash) throw new AuthenticatorInputError("Enter an HTTPS site address.");
    return url.origin;
  }
  async function parse(data,exportable=false) {
    const u=new URL(data);
    if(u.protocol!=="otpauth:" || u.host!=="totp" || u.username || u.password) throw new AuthenticatorInputError("Use a time-based authenticator QR.");
    const q=u.searchParams, name=decodeURIComponent(u.pathname.slice(1)).trim();
    const secret=(q.get("secret")??"").toUpperCase().replace(/=+$/,"");
    const digits=Number(q.get("digits")??6), period=Number(q.get("period")??30);
    const hash={SHA1:"SHA-1",SHA256:"SHA-256",SHA512:"SHA-512"}[(q.get("algorithm")??"SHA1").toUpperCase()];
    if (!name) throw new AuthenticatorInputError("The authenticator link is missing its account label.");
    if (!/^[A-Z2-7]{2,1024}$/.test(secret)) throw new AuthenticatorInputError("The link needs a Base32 setup key.");
    if (![6,7,8].includes(digits)) throw new AuthenticatorInputError("Choose 6, 7, or 8 digits.");
    if (!Number.isSafeInteger(period) || period<1 || period>3600) throw new AuthenticatorInputError("The code period must be 1 to 3600 seconds.");
    if (!hash) throw new AuthenticatorInputError("Use SHA1, SHA256 or SHA512.");
    const bits=[...secret].map(c=>"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5,"0")).join("");
    const bytes=Uint8Array.from(bits.match(/.{8}/g),s=>parseInt(s,2));
    const key=await crypto.subtle.importKey("raw",bytes,{name:"HMAC",hash},exportable,["sign"]);
    bytes.fill(0);
    return {id:crypto.randomUUID(),name,digits,period,key};
  }
  async function generate(entry, time=Date.now()) {
    const counter=Math.floor(time/(entry.period*1000));
    const message=new DataView(new ArrayBuffer(8));
    message.setBigUint64(0,BigInt(counter));
    const mac=new DataView(await crypto.subtle.sign("HMAC",entry.key,message.buffer));
    const offset=mac.getUint8(mac.byteLength-1)&15;
    const code=String((mac.getUint32(offset)&0x7fffffff)%10**entry.digits).padStart(entry.digits,"0");
    return {code,expires:(counter+1)*entry.period*1000};
  }
  function parseInput(value, title, exportable=false) {
    const input=value.trim();
    if (/^otpauth:\/\//i.test(input)) return parse(input,exportable);
    const key=input.replace(/\s/g,"").toUpperCase();
    if (!/^[A-Z2-7]{2,1024}=*$/.test(key)) throw new AuthenticatorInputError("Enter a Base32 setup key using letters A–Z and digits 2–7.");
    return parse("otpauth://totp/"+encodeURIComponent(title)+"?secret="+encodeURIComponent(key),exportable);
  }
  // A Papamo account holds up to its plan's limit, and everything in it syncs.
  function itemLimit(plus) { return plus === true ? 5000 : 5; }
  function limitMessage(limit) {
    // The popup links "upgrade your plan" to the plans on papamo.dev.
    return limit===5 ? "Free includes 5 authenticators. Remove one, or upgrade your plan." : "Your plan includes 5,000 authenticators. Remove one before adding more.";
  }
  // Whose authenticators are in use: the signed-in Papamo account's, or this browser's own
  // ("local") while a self-hosted pVault is connected without one. Local ones never sync and have
  // no limit.
  async function owner() {
    const {autofillAccount:account,pair}=await api.storage.session.get(["autofillAccount","pair"]);
    if(account && account.expires>Date.now())return {owner:account.subject,account};
    if(pair?.token && !pair.subject)return {owner:"local",account:null};
    return {owner:null,account:null};
  }
  return {parse,parseInput,origin,generate,itemLimit,limitMessage,owner,
    list:owner=>run("readonly",s=>s.index("owner").getAll(owner)),
    saveAll:entries=>navigator.locks.request("authenticator-writes",async()=>{
      const {owner:current,account}=await owner();
      if(!current || entries.some(entry=>entry.owner!==current))
        throw new AuthenticatorInputError("Sign in again to add an authenticator.");
      if(account){
        const limit=itemLimit(account.plus);
        const count=await run("readonly",s=>s.index("owner").count(account.subject));
        if(count+entries.length>limit)throw new AuthenticatorInputError(limitMessage(limit));
      }
      return run("readwrite",store=>{
      let last;
      for(const entry of entries) last=store.add(entry);
      return last;
      });
    }),
    save:entry=>navigator.locks.request("authenticator-writes",()=>run("readwrite",s=>s.put(entry))),
    remove:id=>navigator.locks.request("authenticator-writes",()=>run("readwrite",s=>s.delete(id))),
    // The cloud vault keeps its baseline under the owner; the desktop app bridge under "bridge:"+owner.
    async baseline(owner,key=owner) {
      const db=await open();
      return new Promise((resolve,reject)=>{
        const req=db.transaction("sync").objectStore("sync").get(key);
        req.onsuccess=()=>resolve(req.result?.hashes ?? {});
        req.onerror=()=>reject(req.error);
      });
    },
    async applySync(owner,previous,restored,hashes,key=owner) {
      const db=await open();
      return new Promise((resolve,reject)=>{
        const tx=db.transaction(["accounts","sync"],"readwrite"), store=tx.objectStore("accounts");
        for(const entry of previous)store.delete(entry.id);
        for(const entry of restored)store.add({...entry,owner});
        tx.objectStore("sync").put({owner:key,hashes});
        tx.oncomplete=resolve;
        tx.onabort=()=>reject(tx.error);
      });
    }
  };
})();

async function portableTotpUri(entry) {
  const bytes=new Uint8Array(await crypto.subtle.exportKey("raw",entry.key));
  const alphabet="ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let buffer=0,bits=0,secret="";
  try {
    for(const byte of bytes){
      buffer=(buffer<<8)|byte;bits+=8;
      while(bits>=5){bits-=5;secret+=alphabet[(buffer>>>bits)&31];}
    }
    if(bits)secret+=alphabet[(buffer<<(5-bits))&31];
    const query=new URLSearchParams({secret,algorithm:entry.key.algorithm.hash.name.replace("-",""),digits:String(entry.digits),period:String(entry.period)});
    return "otpauth://totp/"+encodeURIComponent(entry.name)+"?"+query;
  } finally {bytes.fill(0);}
}
