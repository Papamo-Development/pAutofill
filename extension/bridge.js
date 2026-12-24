// Optional link to the pAutofill desktop app on this computer (http://127.0.0.1:47835).
// The extension works fully without it: every call here fails quietly when the app is not
// running, and nothing else waits on it. Only the extension worker loads this script.
const bridge = (() => {
  const origin = "http://127.0.0.1:47835";
  const hostedApi = "https://na.sms.papamo.dev/free/v1";
  const alarm = "pautofill-bridge";

  // ---- Checks with no browser state, also run by tests/bridge.test.ts ----

  // The same server forms the popup accepts: HTTPS, or HTTP on this computer, stored without a trailing slash.
  function validServer(value) {
    if (typeof value !== "string" || value.endsWith("/")) return false;
    try {
      const u = new URL(value);
      return !u.username && !u.password && !u.search && !u.hash && u.href.replace(/\/+$/,"") === value &&
        (u.protocol === "https:" || (u.protocol === "http:" && u.hostname === "127.0.0.1"));
    } catch { return false; }
  }
  const optional = (value, type) => value === undefined || typeof value === type;
  function validPair(pair) {
    return !!pair && typeof pair === "object" && /^[0-9a-f]{64}$/i.test(pair.token ?? "") &&
      typeof pair.key === "string" && /^(?:\S{32}|[0-9a-f]{64})$/.test(pair.key) && validServer(pair.server) &&
      optional(pair.username, "string") && optional(pair.subject, "string") && optional(pair.personalKit, "boolean") &&
      // A papamo.dev inbox always names its account.
      (pair.server !== hostedApi || !!pair.subject);
  }
  function validAccount(account, now) {
    return !!account && typeof account === "object" && /^[a-f0-9]{64}$/.test(account.token ?? "") &&
      typeof account.subject === "string" && !!account.subject && typeof account.username === "string" &&
      !!account.username && Number.isFinite(account.expires) && account.expires > now && optional(account.plus, "boolean");
  }
  // Copy only the known fields, so nothing else the app sends lands in session storage.
  function cleanPair(p) {
    const out = {key:p.key, token:p.token, server:p.server};
    for (const name of ["username","subject","personalKit"]) if (p[name] !== undefined) out[name] = p[name];
    return out;
  }
  function cleanAccount(a) {
    const out = {token:a.token, expires:a.expires, username:a.username, subject:a.subject};
    if (a.plus !== undefined) out.plus = a.plus;
    return out;
  }
  // Decide what to take from the app and what to give it. A sign-in here is never replaced:
  // only a missing or expired part is restored, and only when it belongs to the same account.
  function planSession(local, remote, now, {restore = true, server} = {}) {
    const lp = validPair(local?.pair) ? local.pair : null;
    const la = validAccount(local?.account, now) ? local.account : null;
    let rp = validPair(remote?.pair) ? cleanPair(remote.pair) : null;
    const ra = validAccount(remote?.account, now) ? cleanAccount(remote.account) : null;
    if (rp && ra && rp.subject && rp.subject !== ra.subject) rp = null;
    const localSubject = la?.subject || lp?.subject || null;
    const remoteSubject = ra?.subject || rp?.subject || null;
    if (localSubject && remoteSubject && localSubject !== remoteSubject)
      return {restore:{}, push:null, conflict:true};
    const take = {};
    if (restore) {
      // The server choice lives in local storage and survives a restart; keep it.
      if (!lp && rp && (!server || server === rp.server) && (!rp.subject || !localSubject || rp.subject === localSubject)) take.pair = rp;
      if (!la && ra && (!lp?.subject || lp.subject === ra.subject)) take.account = ra;
    }
    const pair = lp ?? take.pair ?? null, account = la ?? take.account ?? null;
    const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
    const differs = (pair && !same(cleanPair(pair), rp)) || (account && !same(cleanAccount(account), ra));
    return {restore:take, push:differs ? {pair:pair && cleanPair(pair), account:account && cleanAccount(account)} : null, conflict:false};
  }
  // The connected inbox an email came to, when it came through an inbox's own address.
  const inboxOf = event => typeof event.inbox === "string" && event.inbox ? {inbox:event.inbox.slice(0, 254)} : {};
  // One email option for suggest(). The setup tab wins as before; a code already filled from
  // either source is not offered again.
  function chooseEmail(tab, app, used, now) {
    const spent = code => typeof code === "string" && used.some(row => row.code === code && row.expires > now);
    if (tab?.expires > now && !spent(tab.code))
      return tab.offer ? {offer:tab.offer, expires:tab.expires, ...inboxOf(tab)} : tab;
    if (app?.expires > now && /^(?=[A-Za-z]*\d)[A-Za-z0-9]{4,8}$/.test(app.code) && !spent(app.code))
      return {offer:"app:" + app.id, expires:app.expires, ...inboxOf(app)};
    return null;
  }
  function remember(used, code, expires, now) {
    return [...used.filter(row => row.expires > now && row.code !== code), {code, expires}].slice(-20);
  }
  function emailEvent(data, now) {
    let event;
    try { event = JSON.parse(data); } catch { return null; }
    if (!/^(?=[A-Za-z]*\d)[A-Za-z0-9]{4,8}$/.test(event?.code ?? "") || !Number.isFinite(event.expires) || event.expires <= now) return null;
    return {code:event.code, expires:Math.min(event.expires, now + 300000),
      sender:typeof event.sender === "string" ? event.sender.slice(0, 200) : "", ...inboxOf(event)};
  }
  // Split complete server-sent events off the buffer.
  function readEvents(buffer) {
    const events = [];
    let boundary;
    while ((boundary = /\r?\n\r?\n/.exec(buffer))) {
      const frame = buffer.slice(0, boundary.index);
      buffer = buffer.slice(boundary.index + boundary[0].length);
      let type = "message";
      const data = [];
      for (const line of frame.split(/\r?\n/)) {
        if (line.startsWith(":")) continue;
        const [, field, value = ""] = /^([^:]*):? ?(.*)$/.exec(line);
        if (field === "event") type = value;
        else if (field === "data") data.push(value);
      }
      if (data.length || type !== "message") events.push({type, data:data.join("\n")});
    }
    return {events, rest:buffer};
  }

  // ---- Talking to the app ----

  const options = {credentials:"omit", redirect:"error", cache:"no-store"};
  const token = async () => (await api.storage.local.get("bridgeToken")).bridgeToken;
  async function detect() {
    try {
      const r = await fetch(origin + "/.well-known/pautofill", {...options, signal:AbortSignal.timeout(1200)});
      return r.ok && (await r.json()).service === "pautofill";
    } catch { return false; }
  }
  // Network errors reach the caller, which drops them: the app is simply not running.
  async function call(path, {method = "GET", body, timeout = 4000} = {}) {
    const bearer = await token();
    if (!bearer) return null;
    const r = await fetch(origin + path, {...options, method, signal:AbortSignal.timeout(timeout),
      headers:{Authorization:"Bearer " + bearer, ...(body ? {"Content-Type":"application/json"} : {})},
      body:body && JSON.stringify(body)});
    if (r.status === 401) { await forget(bearer); return null; }
    return r;
  }
  // The app no longer knows this browser, or you chose Disconnect.
  async function forget(expected) {
    if (expected && await token() !== expected) return;
    await api.storage.local.remove("bridgeToken");
    await api.storage.session.remove(["bridgeAsk","bridgeNote","bridgeSubject","bridgeEmail"]);
    await api.alarms.clear(alarm);
    stream?.abort();
  }
  async function connect() {
    const r = await fetch(origin + "/v1/connect", {...options, method:"POST", signal:AbortSignal.timeout(4000)});
    if (r.status !== 201) throw Error();
    const {id} = await r.json();
    if (!/^[0-9a-f]{32}$/.test(id ?? "")) throw Error();
    await api.storage.session.set({bridgeAsk:{id, state:"waiting"}});
    void (async () => {
      const until = Date.now() + 300000;
      let state = "expired";
      while (Date.now() < until) {
        await new Promise(done => setTimeout(done, 1500));
        // Reading storage also keeps a Chrome worker awake while the app waits for an answer.
        if ((await api.storage.session.get("bridgeAsk")).bridgeAsk?.id !== id) return;
        const check = await fetch(origin + "/v1/connect/" + id, {...options, signal:AbortSignal.timeout(4000)}).catch(() => null);
        if (!check) { state = "unreachable"; break; }
        if (!check.ok) { state = "denied"; break; }
        const answer = await check.json().catch(() => ({}));
        if (answer.status === "pending") continue;
        if (answer.status === "approved" && /^[0-9a-f]{64}$/.test(answer.token ?? "")) {
          await api.storage.local.set({bridgeToken:answer.token});
          await api.storage.session.set({bridgeAsk:{id, state:"connected"}});
          start();
          return;
        }
        state = "denied"; break;
      }
      await api.storage.session.set({bridgeAsk:{id, state}});
    })().catch(() => {});
  }

  // Login pick-up in both directions.
  function syncSession() {
    return navigator.locks.request("pautofill-bridge-session", async () => {
      const r = await call("/v1/session");
      if (!r?.ok) return;
      const remote = await r.json();
      const now = Date.now();
      const local = await api.storage.session.get(["pair","autofillAccount","bridgeNoRestore","bridgeNote"]);
      const {server} = await api.storage.local.get("server");
      const plan = planSession({pair:local.pair, account:local.autofillAccount}, remote, now,
        {restore:local.bridgeNoRestore !== true, server});
      const subject = validAccount(remote?.account, now) ? remote.account.subject : validPair(remote?.pair) ? remote.pair.subject : undefined;
      const note = plan.conflict ? "The desktop app is signed in to a different Papamo account." : "";
      await api.storage.session.set({bridgeSubject:subject ?? null, ...(local.bridgeNote === note ? {} : {bridgeNote:note})});
      const restored = {};
      if (plan.restore.pair) restored.pair = plan.restore.pair;
      if (plan.restore.account) restored.autofillAccount = plan.restore.account;
      if (Object.keys(restored).length) {
        // Check again: a sign-in that finished meanwhile wins.
        const latest = await api.storage.session.get(["pair","autofillAccount"]);
        if (restored.pair && latest.pair) delete restored.pair;
        if (restored.autofillAccount && validAccount(latest.autofillAccount, Date.now())) delete restored.autofillAccount;
        if (restored.pair) await api.storage.local.set({server:restored.pair.server});
        if (Object.keys(restored).length) await api.storage.session.set(restored);
      }
      if (plan.push) await call("/v1/session", {method:"PUT", body:plan.push});
    });
  }

  // Authenticator entries, merged with the vault's three-way rules against a baseline of their own.
  async function syncAuthenticators() {
    return navigator.locks.request("authenticator-writes", async () => {
      const {autofillAccount:a} = await api.storage.session.get("autofillAccount");
      if (!validAccount(a, Date.now()) || !await token()) return false;
      const owner = a.subject, path = "/v1/authenticators?owner=" + encodeURIComponent(owner);
      const {bridgeSubject} = await api.storage.session.get("bridgeSubject");
      if (bridgeSubject && bridgeSubject !== owner) return false;
      const current = await authVault.snapshot(owner), {all, portable} = current;
      const baseKey = "bridge:" + owner;
      const base = await authenticator.baseline(owner, baseKey);
      const limit = authenticator.itemLimit(a.plus);
      let response = await call(path);
      // A 409 carries the app's current entries: merge again with those.
      for (let attempt = 0; attempt < 3 && (response?.ok || response?.status === 409); attempt++) {
        const {revision, entries} = await response.json();
        if (!Number.isSafeInteger(revision) || revision < 0) return false;
        const remote = authVault.validRows(entries);
        const merged = await authVault.merge(current.local, remote, base);
        // Entries the browser cannot send still count toward the plan's limit.
        if (merged.length + all.length - portable.length > limit) return false;
        const restored = await authVault.restore(current, merged);
        if ((await api.storage.session.get("autofillAccount")).autofillAccount?.token !== a.token) return false;
        if (JSON.stringify(merged) !== JSON.stringify(remote)) {
          const put = await call(path, {method:"PUT", body:{revision, entries:merged}});
          if (put?.status === 409) { response = put; continue; }
          if (!put?.ok) return false;
        }
        return authVault.settle(owner, current, merged, restored, base, baseKey);
      }
      return false;
    });
  }

  // Email codes the app received: offered on pages and listed with recent codes.
  async function receiveEmail(data) {
    const event = emailEvent(data, Date.now());
    if (!event) return;
    const {autofillAccount:a, bridgeSubject, bridgeEmail} = await api.storage.session.get(["autofillAccount","bridgeSubject","bridgeEmail"]);
    const signedIn = validAccount(a, Date.now());
    // Codes for another Papamo account are not offered here.
    if (signedIn && bridgeSubject && bridgeSubject !== a.subject) return;
    // A repeated event (for example after reconnecting) keeps its offer.
    if (bridgeEmail?.code === event.code && bridgeEmail.expires === event.expires) return;
    await api.storage.session.set({bridgeEmail:{id:crypto.randomUUID(), ...event}});
    // Same owner, source and label as the setup tab, so recentCodes keeps one row per code.
    await recentCodes.add([{owner:signedIn ? "account:" + a.subject : "receiver:desktop-app", source:"Email",
      label:event.sender, inbox:event.inbox, code:event.code, expires:event.expires}]).catch(() => {});
    await refreshPages();
  }
  async function usedCodes() {
    return (await api.storage.session.get("emailUsed")).emailUsed ?? [];
  }
  async function markUsed(code, expires) {
    await navigator.locks.request("pautofill-email-used", async () =>
      api.storage.session.set({emailUsed:remember(await usedCodes(), code, expires, Date.now())}));
  }
  async function emailOption(tab) {
    const now = Date.now();
    const {bridgeEmail, autofillAccount:a, bridgeSubject} = await api.storage.session.get(["bridgeEmail","autofillAccount","bridgeSubject"]);
    const mismatch = validAccount(a, now) && bridgeSubject && bridgeSubject !== a.subject;
    return chooseEmail(tab, mismatch ? null : bridgeEmail, await usedCodes(), now);
  }
  async function redeem(offer) {
    const {bridgeEmail} = await api.storage.session.get("bridgeEmail");
    if (!bridgeEmail || "app:" + bridgeEmail.id !== offer || bridgeEmail.expires <= Date.now()) return null;
    if ((await usedCodes()).some(row => row.code === bridgeEmail.code && row.expires > Date.now())) return null;
    await api.storage.session.remove("bridgeEmail");
    await markUsed(bridgeEmail.code, bridgeEmail.expires);
    return {code:bridgeEmail.code, expires:bridgeEmail.expires};
  }

  // A Chrome service worker is stopped after about 30 seconds without extension events, and an
  // open fetch does not count. So the event stream is best effort: every chunk it delivers makes
  // an extension call, which keeps the worker running while the app sends events or keep-alives,
  // and if the worker stops anyway the stream is reopened on the next wake-up: browser start,
  // the one-minute alarm below, a code field asking for suggestions, or the popup opening. Each
  // (re)connect starts with "ready", which triggers a cheap catch-up of the session and entries.
  let stream = null;
  async function listen() {
    if (stream) return;
    const bearer = await token();
    if (!bearer || stream) return;
    const controller = stream = new AbortController();
    try {
      const r = await fetch(origin + "/v1/events", {...options, signal:controller.signal,
        headers:{Authorization:"Bearer " + bearer, Accept:"text/event-stream"}});
      if (r.status === 401) { await forget(bearer); return; }
      if (!r.ok || !r.headers.get("content-type")?.startsWith("text/event-stream")) return;
      const reader = r.body.getReader(), decoder = new TextDecoder();
      let buffer = "";
      while (!controller.signal.aborted) {
        const {done, value} = await reader.read();
        if (done) return;
        void api.runtime.getPlatformInfo().catch(() => {});
        const result = readEvents(buffer + decoder.decode(value, {stream:true}));
        buffer = result.rest;
        for (const {type, data} of result.events) {
          if (type === "ready") void catchUp();
          else if (type === "email") await receiveEmail(data).catch(() => {});
          else if (type === "authenticators") void authenticators();
          else if (type === "session") void syncSession().catch(() => {});
        }
        if (buffer.length > 16384) return;
      }
    } catch { /* The app stopped or is not running. */ }
    finally {
      if (stream === controller) stream = null;
      controller.abort();
    }
  }
  async function catchUp() {
    await syncSession().catch(() => {});
    await authenticators();
  }
  // Entries that arrived from the app go on to the cloud vault, if sync is on there.
  async function authenticators() {
    try { if (await syncAuthenticators()) await authVault.synchronize(); } catch {}
  }
  async function refreshPages() {
    const tabs = await api.tabs.query({active:true}).catch(() => []);
    await Promise.all(tabs.filter(tab => tab.url?.startsWith("https://"))
      .map(tab => api.tabs.sendMessage(tab.id, {type:"email:refresh"}).catch(() => {})));
  }
  // Open the stream if it is not open; cheap enough to call on every wake-up.
  function wake() {
    void (async () => {
      if (!await token()) return;
      if (!await api.alarms.get(alarm)) await api.alarms.create(alarm, {periodInMinutes:1});
      await listen();
    })().catch(() => {});
  }
  function start() { wake(); }

  // Listeners are added synchronously by the worker's first run.
  function install() {
    api.runtime.onStartup.addListener(wake);
    api.alarms.onAlarm.addListener(a => { if (a.name === alarm) wake(); });
    api.storage.onChanged.addListener((changes, area) => {
      if (area === "local" && changes.bridgeToken && !changes.bridgeToken.newValue) stream?.abort();
      if (area !== "session" || !(changes.pair || changes.autofillAccount)) return;
      // Signing out here stops this browser session from taking the login back from the app.
      const signedOut = (changes.pair && !changes.pair.newValue && changes.pair.oldValue) ||
        (changes.autofillAccount && !changes.autofillAccount.newValue && changes.autofillAccount.oldValue);
      void (async () => {
        if (signedOut) await api.storage.session.set({bridgeNoRestore:true});
        if (await token()) await syncSession();
      })().catch(() => {});
    });
    api.runtime.onMessage.addListener((msg, sender, reply) => {
      if (sender.id !== api.runtime.id || sender.url !== api.runtime.getURL("popup.html")) return false;
      if (msg?.type === "bridge:connect") { connect().then(() => reply(true), () => reply(false)); return true; }
      if (msg?.type === "bridge:disconnect") { forget().then(() => reply(true), () => reply(false)); return true; }
      if (msg?.type === "bridge:wake") { wake(); void catchUp(); return false; }
      return false;
    });
    wake();
  }

  return {install, wake, detect, emailOption, redeem, markUsed, syncAuthenticators,
    validServer, validPair, validAccount, planSession, chooseEmail, remember, emailEvent, readEvents};
})();
