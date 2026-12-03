const authenticator = (() => {
  let database;
  function open() {
    if (!database) database=new Promise((resolve,reject)=>{
      const req=indexedDB.open("pautofill-authenticator",1);
      req.onupgradeneeded=()=>req.result.createObjectStore("accounts",{keyPath:"id"}).createIndex("owner","owner");
      req.onsuccess=()=>resolve(req.result);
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
    const url=new URL(trimmed.includes("://")?trimmed:"https://"+trimmed);
    if(url.protocol!=="https:" || url.username || url.password || url.pathname!=="/" || url.search || url.hash) throw Error("Enter an HTTPS site address.");
    return url.origin;
  }
  async function parse(data) {
    const u=new URL(data);
    if(u.protocol!=="otpauth:" || u.host!=="totp" || u.username || u.password) throw Error("Use a time-based authenticator QR.");
    const q=u.searchParams, name=decodeURIComponent(u.pathname.slice(1)).trim();
    const secret=(q.get("secret")??"").toUpperCase().replace(/=+$/,"");
    const digits=Number(q.get("digits")??6), period=Number(q.get("period")??30);
    const hash={SHA1:"SHA-1",SHA256:"SHA-256",SHA512:"SHA-512"}[(q.get("algorithm")??"SHA1").toUpperCase()];
    if(!name || !/^[A-Z2-7]{2,1024}$/.test(secret) || ![6,8].includes(digits) || !Number.isSafeInteger(period) || period<1 || period>3600 || !hash) throw Error("Unsupported authenticator QR.");
    const bits=[...secret].map(c=>"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5,"0")).join("");
    const bytes=Uint8Array.from(bits.match(/.{8}/g),s=>parseInt(s,2));
    const key=await crypto.subtle.importKey("raw",bytes,{name:"HMAC",hash},false,["sign"]);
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
  function parseInput(value, title) {
    const input=value.trim();
    if (/^otpauth:\/\//i.test(input)) return parse(input);
    const key=input.replace(/\s/g,"").toUpperCase();
    if (!/^[A-Z2-7]{2,1024}=*$/.test(key)) throw Error("Invalid setup key.");
    return parse("otpauth://totp/"+encodeURIComponent(title)+"?secret="+encodeURIComponent(key));
  }
  return {parse,parseInput,origin,generate,
    list:owner=>run("readonly",s=>s.index("owner").getAll(owner)),
    save:entry=>run("readwrite",s=>s.put(entry)),
    remove:id=>run("readwrite",s=>s.delete(id))
  };
})();
