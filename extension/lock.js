// Locking pAutofill when it is not in use, by the same rules as the desktop app
// (desktop/app/src/backend/lock.rs): it locks 10 minutes after it was last used, when the screen
// locks, after the computer slept and when the browser starts. While locked, no page or popup
// shows a code. A Papamo account unlocks with its password, which papamo.dev checks.
//
// The login (the receiver account and the pVault pairing with its archive key) is also kept in
// storage.local, encrypted with a key derived from the Papamo password, so after a browser
// restart the password alone brings it back. The password itself is never stored.
(() => {
  const api = globalThis.browser ?? chrome;
  const IDLE = 600000;
  const PASSWORD_API = "https://www.papamo.dev/api/pautofill";
  const HOSTED_SMS = "https://na.sms.papamo.dev/free/v1";
  const ROUNDS = 600000;
  const bytes = b64 => Uint8Array.from(atob(b64), ch => ch.charCodeAt(0));
  const text = data => btoa(String.fromCharCode(...new Uint8Array(data)));

  /** POSTs to papamo.dev's password route; throws an Error carrying the message to show. */
  async function call(action, body) {
    let response;
    try {
      response = await fetch(PASSWORD_API + "/" + action, {method:"POST", headers:{"Content-Type":"application/json"},
        body:JSON.stringify(body), credentials:"omit", cache:"no-store", redirect:"error", signal:AbortSignal.timeout(30000)});
    } catch { throw Error("Could not reach Papamo. Check your connection."); }
    const answer = await response.json().catch(() => ({}));
    if (!response.ok) throw Error(typeof answer.error === "string" && answer.error.length < 300 ? answer.error : "Sign-in failed. Try again.");
    return answer;
  }

  async function derive(password, salt) {
    const base = await crypto.subtle.importKey("raw", new TextEncoder().encode(password), "PBKDF2", false, ["deriveBits"]);
    return new Uint8Array(await crypto.subtle.deriveBits({name:"PBKDF2", hash:"SHA-256", salt, iterations:ROUNDS}, base, 256));
  }
  const aes = raw => crypto.subtle.importKey("raw", raw, "AES-GCM", false, ["encrypt","decrypt"]);

  /** Keeps {autofillAccount, pair, smsGrant} encrypted under the password. The key made from the
   *  password stays in storage.session (memory, cleared when the browser closes), so adding the
   *  recovery words later can update the kept login without asking for the password again. */
  async function keep(password, login) {
    const salt = crypto.getRandomValues(new Uint8Array(16));
    const raw = await derive(password, salt);
    await api.storage.session.set({keepKey:{salt:text(salt), key:text(raw)}});
    await rekeep(login);
  }

  async function rekeep(login) {
    const {keepKey} = await api.storage.session.get("keepKey");
    if (!keepKey) return;
    const iv = crypto.getRandomValues(new Uint8Array(12));
    const data = await crypto.subtle.encrypt({name:"AES-GCM", iv}, await aes(bytes(keepKey.key)), new TextEncoder().encode(JSON.stringify(login)));
    const {username, subject} = login.autofillAccount;
    await api.storage.local.set({kept:{username, subject, salt:keepKey.salt, iv:text(iv), data:text(data)}});
  }

  /** The kept login, or null when the password does not open it (it changed since). */
  async function open(password, kept) {
    try {
      const raw = await derive(password, bytes(kept.salt));
      const clear = await crypto.subtle.decrypt({name:"AES-GCM", iv:bytes(kept.iv)}, await aes(raw), bytes(kept.data));
      await api.storage.session.set({keepKey:{salt:kept.salt, key:text(raw)}});
      return JSON.parse(new TextDecoder().decode(clear));
    } catch { return null; }
  }

  /** The Papamo account that unlocks pAutofill: {username, subject}, or null when there is none. */
  async function who() {
    const {kept} = await api.storage.local.get("kept");
    if (kept?.username && kept.subject) return {username:kept.username, subject:kept.subject};
    const {autofillAccount:a} = await api.storage.session.get("autofillAccount");
    return a?.username && a.subject ? {username:a.username, subject:String(a.subject)} : null;
  }

  const isLocked = async () => (await api.storage.session.get("locked")).locked === true;

  /** Locks when a Papamo password can unlock it. Without a Papamo account the browser has no
   *  way to confirm who is at the computer, so local-only and self-hosted setups stay open. */
  async function lockNow() {
    if (await isLocked() || !await who()) return false;
    await api.storage.session.set({locked:true});
    return true;
  }

  /** Notes that pAutofill was used, which keeps it unlocked for another 10 minutes. */
  async function touch() {
    if (!await isLocked()) await api.storage.session.set({lastUsed:Date.now()});
  }

  /** Unlocks with the Papamo password. Throws an Error with the message to show. */
  async function unlock(password) {
    const id = await who();
    if (!id) throw Error("Sign in again.");
    await call("check", {username:id.username, password, subject:id.subject});
    const {kept} = await api.storage.local.get("kept");
    const session = await api.storage.session.get(["autofillAccount","pair","smsGrant"]);
    const restored = kept ? await open(password, kept) : null;
    if (restored) {
      const fresh = {};
      if (!session.autofillAccount && restored.autofillAccount) fresh.autofillAccount = restored.autofillAccount;
      if (!session.pair && restored.pair) fresh.pair = restored.pair;
      if (!session.smsGrant && restored.smsGrant) fresh.smsGrant = restored.smsGrant;
      if (fresh.pair) await api.storage.local.set({server:fresh.pair.server});
      await api.storage.session.set(fresh);
    } else if (session.autofillAccount) {
      // The password changed on papamo.dev: keep the login under the new one.
      await keep(password, {autofillAccount:session.autofillAccount, ...(session.pair ? {pair:session.pair} : {}),
        ...(session.smsGrant ? {smsGrant:session.smsGrant} : {})});
    } else {
      throw Error("Your Papamo password changed. Sign in again with your recovery words.");
    }
    await api.storage.session.set({locked:false, lastUsed:Date.now()});
  }

  /** The archive key from the recovery words or the original key; null if wrong. 12 words give the
   *  32 hex digits of their entropy, 24 words the 64 digits pVault derives for messages. */
  async function recoveryKey(input) {
    const value = input.trim();
    if ((value.length === 32 && !/\s/.test(value)) || /^[0-9a-f]{64}$/.test(value)) return value;
    // Anything but letters separates words, so the numbered list copied from a kit
    // ("01view02rocket…") reads as well as words typed with spaces.
    const words = value.toLowerCase().split(/[^a-z]+/).filter(Boolean);
    if (words.length !== 12 && words.length !== 24) return null;
    const list = await (await fetch(api.runtime.getURL("english.json"))).json();
    const indexes = words.map(word => list.indexOf(word));
    if (indexes.includes(-1)) return null;
    const bits = indexes.map(i => i.toString(2).padStart(11,"0")).join("");
    // One checksum bit follows every 32 bits of entropy.
    const size = words.length * 32 / 3, check = size / 32;
    const entropy = Uint8Array.from(bits.slice(0,size).match(/.{8}/g), b => parseInt(b,2));
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", entropy));
    if (parseInt(bits.slice(size),2) !== (digest[0] >> (8 - check))) return null;
    const hex = data => Array.from(data, b => b.toString(16).padStart(2,"0")).join("");
    if (words.length === 12) return hex(entropy);
    const root = await crypto.subtle.importKey("raw", entropy, {name:"HMAC", hash:"SHA-256"}, false, ["sign"]);
    return hex(new Uint8Array(await crypto.subtle.sign("HMAC", root, new TextEncoder().encode("pSMS archive encryption v2"))));
  }

  /** Imports an archive key to open text messages: a 24-word kit's 64 digits are the bytes
   *  themselves, an older key is used as its 32 characters. */
  const messageKey = key => crypto.subtle.importKey("raw",
    /^[0-9a-f]{64}$/.test(key) ? Uint8Array.from(key.match(/../g), b => parseInt(b,16)) : new TextEncoder().encode(key),
    "AES-GCM", false, ["decrypt"]);

  // The recovery kit PDF, as desktop/app/src/backend/recovery.rs reads it. Kits from the pVault
  // app draw uncompressed "01    word" lines; kits from the hosted inbox draw each number and
  // word separately in zlib streams.
  const latin = bytes => Array.from(bytes, b => String.fromCharCode(b)).join("");

  /** Text drawn with Tj in a PDF content stream (a latin-1 string), in drawing order. */
  function drawnText(content) {
    const out = [];
    let i = 0;
    while (i < content.length) {
      let value, end;
      if (content[i] === "<" && content[i + 1] !== "<") {
        end = content.indexOf(">", i);
        if (end < 0) break;
        const digits = content.slice(i + 1, end).replace(/[^0-9a-fA-F]/g, "");
        value = (digits.match(/../g) ?? []).map(pair => String.fromCharCode(parseInt(pair, 16))).join("");
        end += 1;
      } else if (content[i] === "(") {
        let j = i + 1, depth = 0;
        value = "";
        while (j < content.length) {
          const c = content[j];
          if (c === "\\" && j + 1 < content.length) { value += content[j + 1]; j += 2; continue; }
          if (c === "(") depth++;
          else if (c === ")") { if (depth === 0) break; depth--; }
          value += c; j++;
        }
        end = j + 1;
      } else { i++; continue; }
      if (/^\s*Tj/.test(content.slice(end, end + 64))) out.push(value.trim());
      i = end;
    }
    return out;
  }

  /** Inflates zlib data, or null; stops at 4 MB so a hostile file cannot grow without bound. */
  async function inflate(data) {
    try {
      const reader = new Blob([data]).stream().pipeThrough(new DecompressionStream("deflate")).getReader();
      const parts = [];
      let size = 0;
      for (;;) {
        const {done, value} = await reader.read();
        if (done) break;
        size += value.length;
        if (size > 4 << 20) { await reader.cancel(); break; }
        parts.push(value);
      }
      return latin(new Uint8Array(await new Blob(parts).arrayBuffer()));
    } catch { return null; }
  }

  /** The archive key from a recovery kit PDF or a text file with the words or the key (bytes),
   *  or null. */
  async function kitKey(bytes) {
    const pdf = latin(bytes);
    if (!pdf.startsWith("%PDF")) {
      try { return await recoveryKey(new TextDecoder("utf-8", {fatal:true}).decode(bytes)); } catch { return null; }
    }
    const contents = [pdf];
    let at = 0;
    for (;;) {
      const start = pdf.indexOf("stream", at);
      if (start < 0) break;
      at = start + 6;
      if (pdf.slice(start - 3, start) === "end") continue;
      let body = start + 6;
      if (pdf[body] === "\r") body++;
      if (pdf[body] === "\n") body++;
      const stop = pdf.indexOf("endstream", body);
      if (stop < 0) break;
      // The line break before "endstream" isn't data, but the data itself can end in one too.
      for (let last = stop;; last--) {
        const inflated = await inflate(bytes.slice(body, last));
        if (inflated) contents.push(inflated);
        if (inflated || last <= body || !/[\r\n]/.test(pdf[last - 1])) break;
      }
    }
    const texts = contents.flatMap(drawnText);
    const number = s => /^\d\d$/.test(s) && +s >= 1 && +s <= 24 ? +s : 0;
    const words = new Array(24).fill(null);
    texts.forEach((text, i) => {
      const parts = text.split(/\s+/).filter(Boolean);
      const n = number(parts[0] ?? "");
      if (!n || words[n - 1]) return;
      if (parts.length === 2) words[n - 1] = parts[1].toLowerCase();
      else if (parts.length === 1 && /^[a-z]+$/.test(texts[i + 1] ?? "")) words[n - 1] = texts[i + 1];
    });
    const kit = words.slice(12).some(Boolean) ? words : words.slice(0, 12);
    if (kit.every(Boolean)) return recoveryKey(kit.join(" "));
    const key = texts.find(t => t.length === 32 && !t.includes(" ") && /^[\x21-\x7e]+$/.test(t));
    return key ?? null;
  }

  /** Signs in with the Papamo username and password, and the recovery words when given.
   *  Returns the account grant. Throws an Error with the message to show. */
  async function signIn(username, password, words) {
    username = username.trim();
    if (!username || !password) throw Error("Enter your username and password.");
    const key = words?.trim() ? await recoveryKey(words) : null;
    if (words?.trim() && !key) throw Error("Check your recovery words.");
    const grant = await call("sign-in", {username, password});
    const hex = value => /^[0-9a-f]{64}$/.test(value ?? "");
    if (grant.version !== 1 || !grant.subject || !grant.username || !hex(grant.autofill?.token) || !hex(grant.sms?.token)
      || !(grant.autofill.expires > Date.now()) || grant.sms.server !== HOSTED_SMS)
      throw Error("Papamo sent a sign-in this version of pAutofill cannot use. Update the extension.");
    const autofillAccount = {token:grant.autofill.token, expires:grant.autofill.expires,
      plus:grant.autofill.plus === true || grant.plus === true, username:grant.username, subject:String(grant.subject)};
    const {pair:old} = await api.storage.session.get("pair");
    // Without new words, a pairing for the same account keeps its key with the new session.
    const pair = key ? {personalKit:true, key, token:grant.sms.token, server:HOSTED_SMS, subject:autofillAccount.subject, username:grant.username}
      : old?.key && old.subject === autofillAccount.subject && old.server === HOSTED_SMS ? {...old, token:grant.sms.token, username:grant.username} : null;
    // Without the archive key yet, the pVault session waits for the recovery words.
    const smsGrant = pair ? null : {server:HOSTED_SMS, token:grant.sms.token};
    if (pair) await api.storage.local.set({server:HOSTED_SMS});
    else await api.storage.session.remove("pair");
    await api.storage.session.remove(["smsGrant","recoverySkipped"]);
    await api.storage.session.set({autofillAccount, ...(pair ? {pair} : {smsGrant}), locked:false, lastUsed:Date.now()});
    await api.storage.local.set({lastUsername:autofillAccount.username});
    await keep(password, {autofillAccount, ...(pair ? {pair} : {smsGrant})});
    return autofillAccount;
  }

  // A 24-word kit made for an account that already had a 12-word one doesn't open its messages here:
  // the older key is kept inside the password vault, which only pVault on the web reads.
  const wrongKey = key => key.length === 64
    ? "This kit doesn't open your text messages. Try your older 12-word kit."
    : "These recovery words do not open this account's messages. Use the account's own recovery kit.";

  /** Whether a key opens the account's recent text messages; null when there are none to try, or
   *  they can't be reached. */
  async function opensMessages(key, {server, token}) {
    try {
      const response = await fetch(server + "/otp/recent", {headers:{Authorization:"Bearer " + token}, redirect:"error",
        cache:"no-store", credentials:"omit", signal:AbortSignal.timeout(5000)});
      const rows = response.ok ? await response.json() : [];
      if (!rows.length) return null;
      const cipher = await messageKey(key);
      for (const row of rows) {
        try {
          const sealed = bytes(row.body);
          await crypto.subtle.decrypt({name:"AES-GCM", iv:sealed.slice(0,12)}, cipher, sealed.slice(12));
          return true;
        } catch { /* Sealed with another key. */ }
      }
      return false;
    } catch { return null; }
  }

  /** Settles a key that could not be tried when it was entered, once messages arrive: kept if it
   *  opened one, otherwise forgotten, which asks for the recovery kit again. */
  async function settleKey(token, opened) {
    const {pair, autofillAccount:a} = await api.storage.session.get(["pair","autofillAccount"]);
    if (!pair?.unverified || pair.token !== token || !a) return;
    if (opened) {
      const {unverified, ...sure} = pair;
      await api.storage.session.set({pair:sure});
      return rekeep({autofillAccount:a, pair:sure});
    }
    const smsGrant = {server:pair.server, token:pair.token};
    await api.storage.session.set({smsGrant, recoveryError:wrongKey(pair.key)});
    await api.storage.session.remove("pair");
    await rekeep({autofillAccount:a, smsGrant});
  }

  /** Unlocks text messages with the recovery words, or the bytes of the recovery kit PDF, after
   *  signing in. Throws an Error with the
   *  message to show. */
  async function addKey(words) {
    const key = typeof words === "string" ? await recoveryKey(words) : await kitKey(words);
    if (!key) throw Error(typeof words === "string" ? "Check your recovery words." : "This file doesn't look like a pVault recovery kit.");
    const {autofillAccount:a, smsGrant} = await api.storage.session.get(["autofillAccount","smsGrant"]);
    if (!a || !smsGrant) throw Error("Sign in again.");
    const opens = await opensMessages(key, smsGrant);
    if (opens === false) throw Error(wrongKey(key));
    // Nothing to try the key on yet: the first messages to arrive decide (see rejectKey).
    const pair = {personalKit:true, key, token:smsGrant.token, server:smsGrant.server, subject:a.subject, username:a.username,
      ...(opens ? {} : {unverified:true})};
    await api.storage.local.set({server:smsGrant.server});
    await api.storage.session.set({pair});
    await api.storage.session.remove(["smsGrant","recoveryError"]);
    await rekeep({autofillAccount:a, pair});
  }

  /** Which page the toolbar shows instead of the codes: "unlock", "sign-in", "recovery", or
   *  null for none. pAutofill needs a Papamo account or a pVault server of one's own. */
  async function page() {
    if (await isLocked()) return "unlock";
    const {autofillAccount:a, pair, smsGrant, recoverySkipped} =
      await api.storage.session.get(["autofillAccount","pair","smsGrant","recoverySkipped"]);
    const account = a?.expires > Date.now() ? a : null;
    if (!account && !pair) return "sign-in";
    if (account && !pair && smsGrant && recoverySkipped !== account.subject) return "recovery";
    return null;
  }

  /** Signing out forgets the kept login too. */
  async function forget() {
    await api.storage.local.remove("kept");
    await api.storage.session.remove(["autofillAccount","pair","signin","recentCodes","smsGrant","keepKey","recoverySkipped","recoveryError"]);
    await api.storage.session.set({locked:false});
  }

  globalThis.pautofillLock = {IDLE, isLocked, lockNow, touch, unlock, signIn, addKey, page, who, recoveryKey, kitKey, messageKey, settleKey, forget};
})();
