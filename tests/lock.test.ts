import {afterEach, beforeEach, expect, test} from "bun:test";
import {readFileSync} from "node:fs";
import {deflateSync} from "node:zlib";

// extension/lock.js against in-memory storage and a stand-in for papamo.dev's password route,
// where "right" is the password (and "new" once it has been changed).
const extension = new URL("../extension/", import.meta.url);
const source = readFileSync(new URL("lock.js", extension), "utf8");
const hex = (c: string) => c.repeat(64);
// The standard 12-word test phrase: all-zero entropy.
const words = "abandon ".repeat(11) + "about";
// The 24-word one, and the messages key pVault derives from it.
const words24 = "abandon ".repeat(23) + "art";
const key24 = "f4055d9254c9477ea1473c7195d099ecaa87978052bc29af095374782abc5300";
const realFetch = globalThis.fetch;
let password = "right";
let checks = 0;
let recent: {body: string}[] = [];

type Lock = {
  isLocked(): Promise<boolean>; lockNow(): Promise<boolean>; touch(): Promise<void>;
  unlock(p: string): Promise<void>; signIn(u: string, p: string, w?: string): Promise<{subject: string}>;
  who(): Promise<{username: string; subject: string} | null>; forget(): Promise<void>;
  recoveryKey(w: string): Promise<string | null>; addKey(w: string | Uint8Array): Promise<void>; kitKey(b: Uint8Array): Promise<string | null>;
  messageKey(k: string): Promise<CryptoKey>; settleKey(token: string, opened: boolean): Promise<void>;
  page(): Promise<"unlock" | "sign-in" | "recovery" | null>;
};
let lock: Lock;
let areas: Record<string, Map<string, unknown>>;

function area(name: string) {
  return {
    async get(keys: string | string[]) {
      const list = typeof keys === "string" ? [keys] : keys;
      return Object.fromEntries(list.filter(k => areas[name].has(k)).map(k => [k, structuredClone(areas[name].get(k))]));
    },
    async set(values: Record<string, unknown>) {
      for (const [k, v] of Object.entries(values)) areas[name].set(k, structuredClone(v));
    },
    async remove(keys: string | string[]) {
      for (const k of typeof keys === "string" ? [keys] : keys) areas[name].delete(k);
    },
  };
}

function papamo(url: string, body: Record<string, string>) {
  const action = url.split("/").pop();
  const json = (data: unknown, status = 200) => Response.json(data, {status});
  if (body.username !== "ana" || body.password !== password) return json({error: "Wrong username or password."}, 401);
  if (action === "check") {
    checks++;
    return body.subject === "42" ? json({ok: true}) : json({error: "That is a different Papamo account."}, 403);
  }
  return json({
    version: 1, username: "ana", subject: "42", plus: false,
    autofill: {server: "https://autofill.papamo.dev", token: hex("a"), expires: Date.now() + 3600000, plus: false, plus_expires: null},
    sms: {server: "https://na.sms.papamo.dev/free/v1", token: hex("b"), expires: null},
  });
}

beforeEach(() => {
  password = "right";
  checks = 0;
  recent = [];
  areas = {local: new Map(), session: new Map()};
  const g = globalThis as Record<string, unknown>;
  g.chrome = {
    storage: {local: area("local"), session: area("session")},
    runtime: {getURL: (path: string) => new URL(path, extension).href},
  };
  g.fetch = async (input: string, init?: RequestInit) =>
    input.startsWith("https://www.papamo.dev/api/pautofill/") ? papamo(input, JSON.parse(String(init?.body)))
      : input.endsWith("/otp/recent") ? Response.json(recent) : realFetch(input);
  (0, eval)(source);
  lock = g.pautofillLock as Lock;
});

afterEach(() => {
  globalThis.fetch = realFetch;
  delete (globalThis as Record<string, unknown>).chrome;
});

/** What a browser restart leaves: storage.local only. */
const restart = () => { areas.session = new Map(); };

test("recovery words become the archive key", async () => {
  expect(await lock.recoveryKey(words)).toBe("0".repeat(32));
  expect(await lock.recoveryKey("abandon ".repeat(12).trim())).toBeNull();
  // The numbered list copied from a kit.
  const numbered = words.split(" ").map((w, i) => String(i + 1).padStart(2, "0") + w).join("");
  expect(await lock.recoveryKey(numbered)).toBe("0".repeat(32));
  expect(await lock.recoveryKey("01. abandon\n02 abandon " + "abandon ".repeat(9) + "12about")).toBe("0".repeat(32));
});

test("signing in keeps the login under the password, never the password itself", async () => {
  const account = await lock.signIn(" ana ", "right", words);
  expect(account.subject).toBe("42");
  const session = areas.session;
  expect((session.get("pair") as {key: string}).key).toBe("0".repeat(32));
  expect(session.get("locked")).toBe(false);
  const kept = areas.local.get("kept") as Record<string, string>;
  expect(kept.username).toBe("ana");
  expect(JSON.stringify([...areas.local.values()])).not.toContain("right");
  expect(JSON.stringify(kept)).not.toContain(hex("a"));
  await expect(lock.signIn("ana", "wrong", words)).rejects.toThrow("Wrong username or password.");
  await expect(lock.signIn("ana", "right", "not twelve words")).rejects.toThrow("Check your recovery words.");
});

test("after a browser restart the password alone brings the login back", async () => {
  await lock.signIn("ana", "right", words);
  restart();
  expect(await lock.lockNow()).toBe(true);
  expect(await lock.isLocked()).toBe(true);
  expect(await lock.who()).toEqual({username: "ana", subject: "42"});
  await expect(lock.unlock("wrong")).rejects.toThrow("Wrong username or password.");
  expect(await lock.isLocked()).toBe(true);
  await lock.unlock("right");
  expect(checks).toBe(1);
  expect(await lock.isLocked()).toBe(false);
  expect((areas.session.get("pair") as {key: string}).key).toBe("0".repeat(32));
  expect((areas.session.get("autofillAccount") as {token: string}).token).toBe(hex("a"));
});

test("a changed password unlocks a running browser, and only a new sign-in after a restart", async () => {
  await lock.signIn("ana", "right", words);
  await lock.lockNow();
  password = "new";
  // Still signed in: the login is kept again under the new password.
  await lock.unlock("new");
  restart();
  await lock.lockNow();
  await lock.unlock("new");
  expect(await lock.isLocked()).toBe(false);

  // Restarted before unlocking with the changed password: the kept login cannot be opened.
  password = "newer";
  restart();
  await lock.lockNow();
  await expect(lock.unlock("newer")).rejects.toThrow("Sign in again with your recovery words.");
});

test("without a Papamo account there is nothing that can unlock it, so it stays open", async () => {
  expect(await lock.lockNow()).toBe(false);
  expect(await lock.isLocked()).toBe(false);
  await lock.signIn("ana", "right");
  await lock.forget();
  restart();
  expect(await lock.lockNow()).toBe(false);
});

test("signing in without the recovery words asks for them next, once, and keeps them locked away", async () => {
  expect(await lock.page()).toBe("sign-in");
  await lock.signIn("ana", "right");
  expect(await lock.page()).toBe("recovery");
  expect(areas.local.get("lastUsername")).toBe("ana");
  await expect(lock.addKey("not the words")).rejects.toThrow("Check your recovery words.");
  await lock.addKey(words);
  expect(await lock.page()).toBe(null);
  // Locked and unlocked again with the password, the key added later comes back too.
  areas.session.delete("pair");
  await lock.lockNow();
  expect(await lock.page()).toBe("unlock");
  await lock.unlock("right");
  expect((areas.session.get("pair") as {key: string}).key).toBe(await lock.recoveryKey(words));
});

test("skipping the recovery words, and logging out from the lock", async () => {
  await lock.signIn("ana", "right");
  areas.session.set("recoverySkipped", "42");
  expect(await lock.page()).toBe(null);
  await lock.lockNow();
  expect(await lock.page()).toBe("unlock");
  await lock.forget();
  expect(await lock.page()).toBe("sign-in");
  expect(await lock.who()).toBe(null);
});

/** A text message as pVault seals it, under the raw bytes of an archive key. */
async function sealed(raw: Uint8Array<ArrayBuffer>) {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const key = await crypto.subtle.importKey("raw", raw, "AES-GCM", false, ["encrypt"]);
  const body = await crypto.subtle.encrypt({name: "AES-GCM", iv}, key, new TextEncoder().encode("{}"));
  return {body: Buffer.concat([iv, Buffer.from(body)]).toString("base64")};
}
const bytes24 = Uint8Array.from(Buffer.from(key24, "hex"));
const bytes12 = new TextEncoder().encode("0".repeat(32));

test("a 24-word kit gives pVault's messages key, which opens messages", async () => {
  expect(await lock.recoveryKey(words24)).toBe(key24);
  expect(await lock.recoveryKey(key24)).toBe(key24);
  expect(await lock.recoveryKey("abandon ".repeat(24).trim())).toBeNull();
  expect(await lock.recoveryKey(words24.split(" ").slice(6).join(" "))).toBeNull();
  recent = [await sealed(bytes24)];
  await lock.signIn("ana", "right");
  await lock.addKey(words24);
  expect(areas.session.get("pair")).toMatchObject({key: key24});
  expect(areas.session.get("pair")).not.toHaveProperty("unverified");
  expect(await lock.page()).toBe(null);
});

test("a kit that opens none of the account's messages is refused", async () => {
  recent = [await sealed(bytes12)];
  await lock.signIn("ana", "right");
  await expect(lock.addKey(words24)).rejects.toThrow("Try your older 12-word kit.");
  expect(await lock.page()).toBe("recovery");
  await lock.addKey(words);
  expect(await lock.page()).toBe(null);
});

test("a kit entered before any message arrived is settled by the first ones", async () => {
  await lock.signIn("ana", "right");
  await lock.addKey(words24);
  await lock.settleKey(hex("b"), true);
  expect(areas.session.get("pair")).not.toHaveProperty("unverified");
  await lock.settleKey(hex("b"), false);
  expect(await lock.page()).toBe(null);

  await lock.forget();
  await lock.signIn("ana", "right");
  await lock.addKey(words24);
  await lock.settleKey(hex("b"), false);
  expect(await lock.page()).toBe("recovery");
  // The kept login forgets the key too.
  restart();
  await lock.lockNow();
  await lock.unlock("right");
  expect(await lock.page()).toBe("recovery");
});

test("reads the recovery kit PDF from the pVault app and from the hosted inbox", async () => {
  const list = words.split(" ");
  const key = await lock.recoveryKey(words);
  const ascii = (text: string) => new TextEncoder().encode(text);
  // The pVault app draws "01    word" as literal strings, uncompressed.
  const app = "%PDF-1.7\n5 0 obj\n<< /Length 0 >>\nstream\nBT /Body 28 Tf 44 783 Td (pVault) Tj ET\n"
    + list.map((w, i) => `BT /Body 15 Tf 64 461 Td (${String(i + 1).padStart(2, "0")}    ${w}) Tj ET\n`).join("")
    + "endstream\nendobj\n%%EOF";
  expect(await lock.kitKey(ascii(app))).toBe(key);
  // The hosted inbox draws each number and word as separate hex strings in a zlib stream.
  const hexOf = (t: string) => Buffer.from(t).toString("hex").toUpperCase();
  const ops = list.map((w, i) => `BT <${hexOf(String(i + 1).padStart(2, "0"))}> Tj ET BT <${hexOf(w)}> Tj ET\n`).join("");
  const hosted = Buffer.concat([Buffer.from("%PDF-1.7\n1 0 obj << /Length 1 /Filter /FlateDecode >>\nstream\n"),
    deflateSync(ops), Buffer.from("\nendstream\nendobj\n%%EOF")]);
  expect(await lock.kitKey(new Uint8Array(hosted))).toBe(key);
  expect(await lock.kitKey(ascii("%PDF-1.7 nothing here"))).toBe(null);
  expect(await lock.kitKey(ascii(words + "\n"))).toBe(key);

  const long = words24.split(" ").map((w, i) => `BT <${hexOf(String(i + 1).padStart(2, "0"))}> Tj ET BT <${hexOf(w)}> Tj ET\n`).join("");
  // Padded until the compressed page ends in a line break, which belongs to the data.
  let page = deflateSync(long);
  for (let i = 1; page.at(-1) !== 10 && page.at(-1) !== 13; i++) page = deflateSync(long + "%" + "!".repeat(i));
  expect(await lock.kitKey(new Uint8Array(Buffer.concat([Buffer.from("%PDF-1.7\nstream\n"), page, Buffer.from("\nendstream\n%%EOF")])))).toBe(key24);

  await lock.signIn("ana", "right");
  await expect(lock.addKey(ascii("%PDF-1.7 nothing here"))).rejects.toThrow("recovery kit");
  await lock.addKey(new Uint8Array(hosted));
  expect(await lock.page()).toBe(null);
});
