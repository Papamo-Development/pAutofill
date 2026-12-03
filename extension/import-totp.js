// Google Authenticator's migration payload uses protobuf varints and length-delimited fields.
function protobufFields(bytes) {
  let offset = 0;
  function integer() {
    let value = 0n;
    for (let shift = 0n; offset < bytes.length && shift <= 63n; shift += 7n) {
      const byte = bytes[offset++];
      value |= BigInt(byte & 127) << shift;
      if (byte < 128) return value;
    }
    throw new AuthenticatorInputError("Invalid transfer data.");
  }
  const fields = new Map();
  while (offset < bytes.length) {
    const tag = Number(integer()), number = Math.floor(tag / 8), wire = tag % 8;
    if (!Number.isSafeInteger(tag) || !number) throw new AuthenticatorInputError("Invalid transfer field.");
    let value;
    if (wire === 0) value = Number(integer());
    else if (wire === 2) {
      const size = Number(integer());
      if (size > bytes.length - offset) throw new AuthenticatorInputError("Incomplete transfer.");
      value = bytes.subarray(offset, offset + size);
      offset += size;
    } else throw new AuthenticatorInputError("Unsupported transfer field.");
    if (!fields.has(number)) fields.set(number, []);
    fields.get(number).push(value);
  }
  return fields;
}

async function googleTransfer(text, exportable) {
  const url = new URL(text);
  const data = url.searchParams.get("data");
  if (url.host !== "offline" || !data || data.length > 200000) throw new AuthenticatorInputError("Invalid transfer link.");
  const bytes = Uint8Array.from(atob(data.replaceAll(" ", "+").replaceAll("-", "+").replaceAll("_", "/")), c => c.charCodeAt(0));
  try {
    const fields = protobufFields(bytes);
    const entries = [];
    let skipped = 0;
    const decoder = new TextDecoder("utf-8", {fatal:true});
    for (const record of fields.get(1) || []) {
      const values = protobufFields(record);
      const first = n => values.get(n)?.[0];
      if (first(6) !== 2) { skipped++; continue; }
      const hash = ["SHA-1","SHA-1","SHA-256","SHA-512"][first(4) ?? 0];
      const digits = [6,6,8][first(5) ?? 0];
      const secret = first(1);
      if (!hash || !digits || !(secret instanceof Uint8Array) || !secret.length) throw new AuthenticatorInputError("Unsupported transfer account.");
      const account = decoder.decode(first(2)), issuer = decoder.decode(first(3));
      const name = issuer && !account.startsWith(issuer) ? [issuer, account].filter(Boolean).join(": ") : account;
      const key = await crypto.subtle.importKey("raw",secret,{name:"HMAC",hash},exportable,["sign"]);
      entries.push({id:crypto.randomUUID(),name:name || "Authenticator",digits,period:30,key});
    }
    return {entries,skipped,part:(fields.get(4)?.[0] ?? 0)+1,total:fields.get(3)?.[0] || 1};
  } finally { bytes.fill(0); }
}

function backupRecords(backup) {
  if (Array.isArray(backup.accounts)) {
    const records=[];
    for(const account of backup.accounts) for(const vault of account.vaults || []) for(const item of vault.items || [])
      for(const section of item.details?.sections || []) for(const field of section.fields || [])
        if(typeof field.value?.totp==="string") records.push({title:item.overview?.title,secret:field.value.totp});
    return records;
  }
  if(Array.isArray(backup)) return backup.map(e=>e.type?.toLowerCase()==="totp" && {
    title:e.label,secret:e.secret,algorithm:e.algorithm,period:e.period,digits:e.digits
  });
  if (Array.isArray(backup.db?.entries)) {
    return backup.db.entries.map(e => e.type === "totp" && {
      title:[e.issuer,e.name].filter(Boolean).join(": "),secret:e.info.secret,
      algorithm:e.info.algo,digits:e.info.digits,period:e.info.period
    });
  }
  if (backup.servicesEncrypted || backup.encrypted || typeof backup.db === "string") throw new AuthenticatorInputError("Use a decrypted export.");
  if (Array.isArray(backup.services)) {
    return backup.services.map(e => (!e.otp?.tokenType || e.otp.tokenType === "TOTP") && {
      title:[e.name,e.otp?.account].filter(Boolean).join(": "),secret:e.secret,
      algorithm:e.otp?.algorithm,digits:e.otp?.digits,period:e.otp?.period
    });
  }
  if (Array.isArray(backup.items)) {
    return backup.items.map(e => e.login?.totp && {title:e.name,secret:e.login.totp});
  }
  throw new AuthenticatorInputError("Unrecognized backup.");
}

async function importTotp(text, title, exportable=false) {
  const input = text.trim();
  if (/^otpauth-migration:\/\//i.test(input)) return googleTransfer(input,exportable);
  const entries = [];
  let skipped = 0;
  const json=/^[{\[]/.test(input);
  const csv=!json && !/^otpauth:/i.test(input) && input.split(/\r?\n/,1)[0].includes(",");
  if (json || csv) {
    for (const item of csv ? csvRecords(input) : backupRecords(JSON.parse(input))) {
      if (!item?.secret) { skipped++; continue; }
      let value = item.secret;
      if (!/^otpauth:\/\//i.test(value)) {
        const params = new URLSearchParams({secret:value});
        for (const property of ["algorithm","digits","period"]) {
          if (item[property] != null) params.set(property,String(item[property]));
        }
        value = "otpauth://totp/"+encodeURIComponent(item.title || title)+"?"+params;
      }
      const entry = await authenticator.parse(value,exportable);
      entries.push({...entry,name:item.title || entry.name});
    }
  } else {
    const values = /^otpauth:\/\//i.test(input) ? input.split(/\r?\n/).map(s=>s.trim()).filter(Boolean) : [input];
    for (const value of values) entries.push(await authenticator.parseInput(value,title,exportable));
  }
  return {entries,skipped};
}

async function read1Password(file) {
  const archive = new Uint8Array(await file.arrayBuffer());
  const selected = fflate.unzipSync(archive,{filter:entry=>{
    if (entry.name !== "export.data") return false;
    if (entry.originalSize > 16*1024*1024) throw new AuthenticatorInputError("Export is too large.");
    return true;
  }});
  if (!selected["export.data"]) throw new AuthenticatorInputError("Missing 1Password export.");
  return new TextDecoder().decode(selected["export.data"]);
}

// CSV exports can contain quoted commas, escaped quotes and multiline login notes.
function csvRecords(text) {
  const rows = [];
  let row = [], field = "", quoted = false;
  for (let i=0; i<text.length; i++) {
    const c=text[i];
    if (c === '"') {
      if (quoted && text[i+1] === '"') { field += '"'; i++; }
      else quoted = !quoted;
    } else if (!quoted && c === ",") { row.push(field); field=""; }
    else if (!quoted && (c === "\n" || c === "\r")) {
      if (c === "\r" && text[i+1] === "\n") i++;
      row.push(field); rows.push(row); row=[]; field="";
    } else field+=c;
  }
  if (quoted) throw new AuthenticatorInputError("Incomplete CSV.");
  row.push(field); rows.push(row);
  const headers=rows.shift().map(s=>s.trim().toLowerCase());
  const otp=headers.findIndex(s=>["login_totp","otp","totp","one-time password","otpsecret"].includes(s));
  if (otp<0) throw new AuthenticatorInputError("Missing TOTP column.");
  const name=headers.findIndex(s=>["name","title"].includes(s));
  return rows.filter(r=>r.some(Boolean)).map(r=>r[otp] && {secret:r[otp],title:r[name]});
}
