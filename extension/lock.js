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

  /** The 32-character archive key from the 12 recovery words or the original key; null if wrong. */
  async function recoveryKey(input) {
    const value = input.trim();
    if (value.length === 32 && !/\s/.test(value)) return value;
    const words = value.toLowerCase().split(/\s+/);
    if (words.length !== 12) return null;
    const list = await (await fetch(api.runtime.getURL("english.json"))).json();
    const indexes = words.map(word => list.indexOf(word));
    if (indexes.includes(-1)) return null;
    const bits = indexes.map(i => i.toString(2).padStart(11,"0")).join("");
    const entropy = Uint8Array.from(bits.slice(0,128).match(/.{8}/g), b => parseInt(b,2));
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", entropy));
    if (parseInt(bits.slice(128),2) !== (digest[0] >> 4)) return null;
    return Array.from(entropy, b => b.toString(16).padStart(2,"0")).join("");
  }

  /** Signs in with the Papamo username and password, and the recovery words when given.
   *  Returns the account grant. Throws an Error with the message to show. */
  async function signIn(username, password, words) {
    username = username.trim();
    if (!username || !password) throw Error("Enter your username and password.");
    const key = words?.trim() ? await recoveryKey(words) : null;
    if (words?.trim() && !key) throw Error("Check your 12 recovery words.");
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

  /** Unlocks text messages with the recovery words after signing in. Throws an Error with the
   *  message to show. */
  async function addKey(words) {
    const key = await recoveryKey(words);
    if (!key) throw Error("Check your 12 recovery words.");
    const {autofillAccount:a, smsGrant} = await api.storage.session.get(["autofillAccount","smsGrant"]);
    if (!a || !smsGrant) throw Error("Sign in again.");
    const pair = {personalKit:true, key, token:smsGrant.token, server:smsGrant.server, subject:a.subject, username:a.username};
    await api.storage.local.set({server:smsGrant.server});
    await api.storage.session.set({pair});
    await api.storage.session.remove("smsGrant");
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
    await api.storage.session.remove(["autofillAccount","pair","signin","recentCodes","smsGrant","keepKey","recoverySkipped"]);
    await api.storage.session.set({locked:false});
  }

  globalThis.pautofillLock = {IDLE, isLocked, lockNow, touch, unlock, signIn, addKey, page, who, recoveryKey, forget};
})();
