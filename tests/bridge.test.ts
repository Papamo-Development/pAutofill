import {afterEach, expect, test} from "bun:test";
import {readFileSync} from "node:fs";
import {startMockBridge} from "./mock-bridge";

const source = (file: string) => readFileSync(new URL("../extension/" + file, import.meta.url), "utf8");
const scripts = ["totp.js", "vault.js", "recent.js", "bridge.js"].map(source).join("\n");
const appOrigin = "http://127.0.0.1:47835";
const hex = (n: number) => "a".repeat(n);
const now = Date.now();
const account = (subject = "42", extra = {}) => ({token: hex(64), expires: now + 3600000, plus: false, username: "kin", subject, ...extra});
const hostedPair = (subject = "42", extra = {}) => ({key: "k".repeat(32), token: "b".repeat(64), server: "https://na.sms.papamo.dev/free/v1", username: "kin", subject, personalKit: true, ...extra});
const key = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

// Storage, locks and an IndexedDB-free authenticator store, enough to run the worker scripts in Bun.
function load(target?: string) {
  const areas: Record<string, Map<string, unknown>> = {local: new Map(), session: new Map()};
  const changeListeners: ((changes: object, area: string) => void)[] = [];
  const area = (name: string) => ({
    async get(keys?: string | string[]) {
      const list = keys === undefined ? [...areas[name].keys()] : typeof keys === "string" ? [keys] : keys;
      return Object.fromEntries(list.filter(k => areas[name].has(k)).map(k => [k, structuredClone(areas[name].get(k))]));
    },
    async set(values: Record<string, unknown>) {
      const changes: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(values)) {
        changes[k] = {oldValue: areas[name].get(k), newValue: structuredClone(v)};
        areas[name].set(k, structuredClone(v));
      }
      queueMicrotask(() => changeListeners.forEach(l => l(changes, name)));
    },
    async remove(keys: string | string[]) {
      const changes: Record<string, unknown> = {};
      for (const k of typeof keys === "string" ? [keys] : keys) if (areas[name].has(k)) {
        changes[k] = {oldValue: areas[name].get(k)};
        areas[name].delete(k);
      }
      if (Object.keys(changes).length) queueMicrotask(() => changeListeners.forEach(l => l(changes, name)));
    },
  });
  const alarms = new Map<string, unknown>();
  const messageListeners: Function[] = [];
  const api = {
    storage: {local: area("local"), session: area("session"), onChanged: {addListener: (l: any) => changeListeners.push(l)}},
    alarms: {get: async (n: string) => alarms.get(n), create: async (n: string, o: unknown) => void alarms.set(n, o),
      clear: async (n: string) => alarms.delete(n), onAlarm: {addListener() {}}},
    runtime: {id: "test", getURL: (p: string) => "chrome-extension://test/" + p, getPlatformInfo: async () => ({}),
      onStartup: {addListener() {}}, onMessage: {addListener: (l: Function) => messageListeners.push(l)}},
    tabs: {query: async () => [], sendMessage: async () => {}},
  };
  const chains = new Map<string, Promise<unknown>>();
  const navigator = {locks: {request(name: string, work: () => unknown) {
    const run = (chains.get(name) ?? Promise.resolve()).then(work);
    chains.set(name, run.catch(() => {}));
    return run;
  }}};
  const fetchApp = (url: string, init?: RequestInit) => fetch(target && url.startsWith(appOrigin) ? target + url.slice(appOrigin.length) : url, init);
  const loaded = new Function("api", "chrome", "navigator", "fetch", "indexedDB",
    scripts + "\nreturn {authenticator, authVault, recentCodes, bridge, portableTotpUri};")(api, api, navigator, fetchApp, undefined);
  // In-memory stand-in for the IndexedDB stores in totp.js.
  const accounts = new Map<string, any>(), baselines = new Map<string, object>();
  Object.assign(loaded.authenticator, {
    list: async (owner: string) => [...accounts.values()].filter(e => e.owner === owner),
    baseline: async (owner: string, k = owner) => baselines.get(k) ?? {},
    applySync: async (owner: string, previous: any[], restored: any[], hashes: object, k = owner) => {
      for (const e of previous) accounts.delete(e.id);
      for (const e of restored) accounts.set(e.id, {...e, owner});
      baselines.set(k, hashes);
    },
  });
  const message = (msg: unknown) => new Promise(resolve => {
    for (const l of messageListeners) if (l(msg, {id: "test", url: api.runtime.getURL("popup.html")}, resolve)) return;
    resolve(undefined);
  });
  return {...loaded, api, areas, accounts, baselines, message};
}
const wait = (ms: number) => new Promise(r => setTimeout(r, ms));
async function until<T>(check: () => T | Promise<T>, ms = 4000) {
  const end = Date.now() + ms;
  for (;;) {
    const value = await check();
    if (value) return value;
    if (Date.now() > end) throw Error("timed out");
    await wait(25);
  }
}
async function entry(ctx: ReturnType<typeof load>, name: string, sites: string[] = [], exportable = true, owner = "42") {
  const parsed = await ctx.authenticator.parse("otpauth://totp/" + encodeURIComponent(name) + "?secret=" + key, exportable);
  const row = {...parsed, sites, owner};
  ctx.accounts.set(row.id, row);
  return row;
}

let mocks: ReturnType<typeof startMockBridge>[] = [];
afterEach(() => { mocks.forEach(m => m.stop()); mocks = []; });
function mock(options = {}) { const m = startMockBridge(options); mocks.push(m); return m; }

test("three-way merge keeps edits, drops deletions and forks conflicting edits deterministically", async () => {
  const {authVault} = load();
  const id = (n: number) => "00000000-0000-4000-8000-00000000000" + n;
  const a = {id: id(1), uri: "otpauth://totp/A?secret=" + key, sites: []};
  const b = {id: id(2), uri: "otpauth://totp/B?secret=" + key, sites: []};
  const c = {id: id(3), uri: "otpauth://totp/C?secret=" + key, sites: []};
  const base = await authVault.hashes([a, b, c]);
  const ours = [{...a, sites: ["https://a.example"]}, c];
  const theirs = [a, {...c, sites: ["https://theirs.example"]}];
  const merged = await authVault.merge(ours, theirs, base);
  expect(merged.map((r: any) => r.id)).toEqual([id(1), id(3)]);
  expect(merged[0].sites).toEqual(["https://a.example"]);
  // Both sides edited C: keep theirs under its ID and ours under a stable fork ID.
  const conflict = await authVault.merge([{...c, sites: ["https://ours.example"]}], theirs, base);
  expect(conflict).toHaveLength(2);
  const again = await authVault.merge([{...c, sites: ["https://ours.example"]}], theirs, base);
  expect(again[1].id).toBe(conflict[1].id);
  expect(conflict[1].id).toMatch(/^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/);
  expect(() => authVault.validRows([a, a])).toThrow();
  expect(() => authVault.validRows([{...a, sites: ["https://a.example/"]}])).toThrow();
});

test("cloud vault sync keeps its own baseline and behaves as before the refactor", async () => {
  const ctx = load();
  const local = await entry(ctx, "Local", ["https://a.example"]);
  await entry(ctx, "Locked", [], false);
  const pair = hostedPair();
  await ctx.api.storage.session.set({autofillAccount: account(), pair});
  await ctx.api.storage.local.set({"authVaultEnabled:42": true});
  const vaultKey = await ctx.authVault.vaultKey(pair.key, "42");
  const remoteRow = {id: "11111111-1111-4111-8111-111111111111", uri: "otpauth://totp/Remote?secret=" + key + "&algorithm=SHA1&digits=6&period=30", sites: []};
  let stored = {revision: 3, items: [await ctx.authVault.seal(vaultKey, [remoteRow])]};
  const puts: any[] = [];
  const original = globalThis.fetch;
  globalThis.fetch = (async (_url: string, init: any = {}) => {
    if (init.method === "PUT") { puts.push(JSON.parse(init.body)); stored = {revision: 4, items: puts.at(-1).items}; return new Response(null, {status: 200}); }
    return Response.json({...stored, limit: 5});
  }) as typeof fetch;
  try {
    expect(await ctx.authVault.synchronize()).toBe("Synced 2 authenticator(s). 1 local-only.");
  } finally { globalThis.fetch = original; }
  expect(puts).toHaveLength(1);
  const sent = await Promise.all(puts[0].items.map((item: string) => ctx.authVault.unseal(vaultKey, item)));
  expect(sent.flat().map((r: any) => r.id).sort()).toEqual([local.id, remoteRow.id].sort());
  expect(Object.keys(ctx.baselines.get("42")!).sort()).toEqual([local.id, remoteRow.id].sort());
  expect(ctx.baselines.has("bridge:42")).toBe(false);
  const names = (await ctx.authenticator.list("42")).map((e: any) => e.name).sort();
  expect(names).toEqual(["Local", "Locked", "Remote"]);
});

test("session plans restore only valid, matching parts and never replace a sign-in here", () => {
  const {bridge} = load();
  const plan = bridge.planSession;
  // Nothing here: take both.
  expect(plan({}, {pair: hostedPair(), account: account()}, now).restore).toEqual({pair: hostedPair(), account: account()});
  // Expired, malformed or inconsistent parts from the app are ignored.
  expect(plan({}, {pair: null, account: account("42", {expires: now - 1})}, now).restore).toEqual({});
  expect(plan({}, {pair: hostedPair("42", {token: "x"}), account: null}, now).restore).toEqual({});
  expect(plan({}, {pair: hostedPair("42", {key: "short"}), account: null}, now).restore).toEqual({});
  expect(plan({}, {pair: hostedPair("42", {server: "http://example.com/v1"}), account: null}, now).restore).toEqual({});
  expect(plan({}, {pair: hostedPair("42", {subject: ""}), account: null}, now).restore).toEqual({});
  expect(plan({}, {pair: hostedPair("7"), account: account("42")}, now).restore).toEqual({account: account("42")});
  expect(plan({}, {pair: null, account: account("42", {token: "A".repeat(64)})}, now).restore).toEqual({});
  // A local pVault on this computer has no subject and is fine.
  const localPair = {key: "k".repeat(32), token: "c".repeat(64), server: "http://127.0.0.1:47832/v1"};
  expect(plan({account: account()}, {pair: localPair, account: account()}, now).restore).toEqual({pair: localPair});
  // Extra fields are dropped.
  expect(plan({}, {pair: {...localPair, extra: 1}, account: null}, now).restore.pair).toEqual(localPair);
  // Different accounts: nothing either way.
  expect(plan({account: account("1")}, {pair: hostedPair("2"), account: account("2")}, now))
    .toEqual({restore: {}, push: null, conflict: true});
  // Signed in here only: give it to the app.
  expect(plan({pair: hostedPair(), account: account()}, {pair: null, account: null}, now).push)
    .toEqual({pair: hostedPair(), account: account()});
  // Already the same: no write.
  expect(plan({pair: hostedPair(), account: account()}, {pair: hostedPair(), account: account()}, now).push).toBeNull();
  // A different server chosen here is kept.
  expect(plan({}, {pair: localPair, account: null}, now, {server: "https://pms.example/v1"}).restore).toEqual({});
  // After signing out in this browser session, nothing comes back.
  expect(plan({}, {pair: hostedPair(), account: account()}, now, {restore: false})).toEqual({restore: {}, push: null, conflict: false});
  // Signed out on both sides: no write.
  expect(plan({}, {pair: null, account: null}, now).push).toBeNull();
});

test("an email code is offered once even when the setup tab and the app both deliver it", () => {
  const {bridge} = load();
  const tab = {offer: "tab-1", expires: now + 60000, code: "123456"};
  const app = {id: "x", code: "123456", expires: now + 60000};
  // The setup tab still wins; its code is not passed on to the page.
  expect(bridge.chooseEmail(tab, app, [], now)).toEqual({offer: "tab-1", expires: tab.expires});
  expect(bridge.chooseEmail(null, app, [], now)).toEqual({offer: "app:x", expires: app.expires});
  const used = bridge.remember([], "123456", now + 60000, now);
  expect(bridge.chooseEmail(tab, app, used, now)).toBeNull();
  expect(bridge.chooseEmail(tab, {...app, code: "654321"}, used, now)).toEqual({offer: "app:x", expires: app.expires});
  // Either source says which connected inbox the email came to.
  expect(bridge.chooseEmail({...tab, inbox: "me@work.example"}, app, [], now)).toEqual({offer: "tab-1", expires: tab.expires, inbox: "me@work.example"});
  expect(bridge.chooseEmail(null, {...app, inbox: "me@work.example"}, [], now)).toEqual({offer: "app:x", expires: app.expires, inbox: "me@work.example"});
  expect(bridge.emailEvent(JSON.stringify({code: "123456", expires: now + 1000, inbox: "me@work.example"}), now).inbox).toBe("me@work.example");
  // The self-hosted receiver tab passes its code directly, as before.
  const direct = {code: "111111", expires: now + 60000, sender: "email alias", verified: false};
  expect(bridge.chooseEmail(direct, null, [], now)).toBe(direct);
  expect(bridge.remember(used, "999999", now - 1, now + 120000)).toEqual([{code: "999999", expires: now - 1}]);
  expect(bridge.emailEvent('{"code":"12ab","expires":1}', now)).toBeNull();
  expect(bridge.emailEvent(JSON.stringify({code: "123456", expires: now + 900000, sender: "x"}), now).expires).toBe(now + 300000);
});

test("recent codes keep one row when both sources list the same email", async () => {
  const {recentCodes} = load();
  await recentCodes.add([{owner: "account:42", source: "Email", label: "shop@example.com", code: "123456", expires: now + 300000}]);
  await recentCodes.add([{owner: "account:42", source: "Email", label: "", code: "123456", expires: now + 299000}]);
  expect(await recentCodes.list()).toHaveLength(1);
  // The inbox is kept whichever source names it.
  await recentCodes.add([{owner: "account:42", source: "Email", label: "shop@example.com", inbox: "me@work.example", code: "123456", expires: now + 298000}]);
  expect((await recentCodes.list())[0].inbox).toBe("me@work.example");
});

test("recent codes take letters and digits but not words", async () => {
  const {recentCodes} = load();
  await recentCodes.add([
    {owner: "account:42", source: "Email", label: "a", code: "ab12cd34", expires: now + 300000},
    {owner: "account:42", source: "Email", label: "b", code: "welcome", expires: now + 300000},
    {owner: "account:42", source: "Email", label: "c", code: "ab12cd34ef", expires: now + 300000},
  ]);
  expect((await recentCodes.list()).map(row => row.code)).toEqual(["ab12cd34"]);
});

test("server-sent events are split into typed events", () => {
  const {bridge} = load();
  const {events, rest} = bridge.readEvents('event: ready\n\n: keep-alive\n\nevent: email\ndata: {"code":"1"}\r\n\r\nevent: sess');
  expect(events).toEqual([{type: "ready", data: ""}, {type: "email", data: '{"code":"1"}'}]);
  expect(rest).toBe("event: sess");
});

test("connecting, session pick-up both ways, and forgetting a revoked browser", async () => {
  const server = mock();
  const ctx = load(server.url);
  ctx.bridge.install();
  expect(await ctx.message({type: "bridge:connect"})).toBe(true);
  expect((await ctx.api.storage.session.get("bridgeAsk")).bridgeAsk.state).toBe("waiting");
  server.approve();
  await until(async () => (await ctx.api.storage.local.get("bridgeToken")).bridgeToken);
  // The app is signed in and this browser restarted with nothing: take the login back.
  server.state.session = {pair: hostedPair(), account: account()};
  server.send("session");
  await until(async () => (await ctx.api.storage.session.get("pair")).pair);
  expect((await ctx.api.storage.session.get("autofillAccount")).autofillAccount).toEqual(account());
  expect((await ctx.api.storage.local.get("server")).server).toBe(hostedPair().server);
  await wait(100);
  expect(server.state.puts).toHaveLength(0);
  // A renewed account here is shared with the app.
  await ctx.api.storage.session.set({autofillAccount: account("42", {expires: now + 7200000})});
  await until(() => server.state.puts.length === 1);
  // Signing out here does not pull the login back, and does not sign the app out.
  await ctx.api.storage.session.remove(["pair", "autofillAccount"]);
  server.send("session");
  await wait(200);
  expect((await ctx.api.storage.session.get("pair")).pair).toBeUndefined();
  expect(server.state.puts).toHaveLength(1);
  // A different account in the app is reported, not adopted.
  await ctx.api.storage.session.set({autofillAccount: account("9")});
  await until(async () => (await ctx.api.storage.session.get("bridgeNote")).bridgeNote);
  expect(server.state.puts).toHaveLength(1);
  // The app forgot this browser: drop the token.
  server.revokeAll();
  server.send("session");
  await until(async () => !(await ctx.api.storage.local.get("bridgeToken")).bridgeToken);
}, 15000);

test("authenticators sync both ways over the bridge with a separate baseline", async () => {
  const server = mock();
  const ctx = load(server.url);
  // Approve a token the mock knows.
  const ask = await (await fetch(server.url + "/v1/connect", {method: "POST"})).json();
  server.approve(ask.id);
  const {token} = await (await fetch(server.url + "/v1/connect/" + ask.id)).json();
  await ctx.api.storage.local.set({bridgeToken: token});
  await ctx.api.storage.session.set({autofillAccount: account()});
  const mine = await entry(ctx, "Mine", ["https://a.example"]);
  const appRow = {id: "22222222-2222-4222-8222-222222222222", uri: "otpauth://totp/App?secret=" + key + "&algorithm=SHA1&digits=6&period=30", sites: []};
  server.setVault("42", [appRow]);
  server.state.conflictNext = 1;
  expect(await ctx.bridge.syncAuthenticators()).toBe(true);
  expect(server.vault("42").entries.map(r => r.id).sort()).toEqual([mine.id, appRow.id].sort());
  const imported = (await ctx.authenticator.list("42")).find((e: any) => e.id === appRow.id);
  expect(imported.key.extractable).toBe(true);
  expect(ctx.baselines.has("bridge:42")).toBe(true);
  expect(ctx.baselines.has("42")).toBe(false);
  // Removed in the app: removed here.
  server.setVault("42", server.vault("42").entries.filter(r => r.id !== mine.id));
  expect(await ctx.bridge.syncAuthenticators()).toBe(true);
  expect((await ctx.authenticator.list("42")).map((e: any) => e.id)).toEqual([appRow.id]);
  // Nothing changed: no write either side.
  const revision = server.vault("42").revision;
  expect(await ctx.bridge.syncAuthenticators()).toBe(false);
  expect(server.vault("42").revision).toBe(revision);
  // Over the free limit: nothing is written.
  server.setVault("42", Array.from({length: 6}, (_, i) => ({...appRow, id: "3333333" + i + "-3333-4333-8333-333333333333"})));
  expect(await ctx.bridge.syncAuthenticators()).toBe(false);
  expect(await ctx.authenticator.list("42")).toHaveLength(1);
});

test("email codes from the app are offered on pages and redeemed once", async () => {
  const server = mock();
  const ctx = load(server.url);
  const ask = await (await fetch(server.url + "/v1/connect", {method: "POST"})).json();
  server.approve(ask.id);
  const {token} = await (await fetch(server.url + "/v1/connect/" + ask.id)).json();
  await ctx.api.storage.local.set({bridgeToken: token});
  await ctx.api.storage.session.set({autofillAccount: account()});
  ctx.bridge.wake();
  await until(() => server.streams() === 1);
  const expires = Date.now() + 120000;
  server.send("email", {code: "483920", expires, sender: "shop@example.com"});
  const offer = await until(() => ctx.bridge.emailOption(null));
  expect(offer.offer).toMatch(/^app:/);
  expect(offer.code).toBeUndefined();
  expect((await ctx.recentCodes.list())[0]).toMatchObject({owner: "account:42", source: "Email", code: "483920"});
  // A replayed event after reconnecting does not create a second offer.
  server.send("email", {code: "483920", expires, sender: "shop@example.com"});
  await wait(100);
  expect((await ctx.bridge.emailOption(null)).offer).toBe(offer.offer);
  expect(await ctx.bridge.redeem(offer.offer)).toEqual({code: "483920", expires});
  expect(await ctx.bridge.redeem(offer.offer)).toBeNull();
  // The setup tab's copy of the same code is no longer offered either.
  expect(await ctx.bridge.emailOption({offer: "tab", code: "483920", expires})).toBeNull();
  await ctx.api.storage.local.remove("bridgeToken");
  await ctx.bridge.redeem("app:none");
});
