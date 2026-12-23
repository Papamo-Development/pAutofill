import {beforeEach, expect, test} from "bun:test";
import {readFileSync} from "node:fs";

// extension/health.js against in-memory storage and a stand-in for the pSMS server.
const source = readFileSync(new URL("../extension/health.js", import.meta.url), "utf8");
const pair = {server: "https://sms.example/v1", token: "t".repeat(64), key: "k".repeat(32)};
const now = 1_700_000_000_000, hour = 3_600_000;
const late = {phones: [{id: "a", last_message_at: now / 1000 - 60, checked_in_at: now / 1000 - 30 * 3600}], recent_messages_7d: 20, missed_at: null};
const fine = {phones: [{id: "a", last_message_at: now / 1000 - 60, checked_in_at: now / 1000 - 3600}], recent_messages_7d: 20, missed_at: null};

type Health = {
  warning(report: unknown, now: number): {kind: string; title: string; detail: string} | null;
  refresh(now?: number): Promise<{warning: unknown} | null>;
  current(now?: number): Promise<{kind: string; title: string} | null>;
  dismiss(kind: string, now?: number): Promise<void>;
};
let health: Health;
let areas: Record<string, Map<string, unknown>>;
let answer: () => Response;
let asked: {url: string; authorization: string | null}[];

function area(name: string) {
  return {
    async get(keys: string | string[]) {
      const list = typeof keys === "string" ? [keys] : keys;
      return Object.fromEntries(list.filter(k => areas[name].has(k)).map(k => [k, structuredClone(areas[name].get(k))]));
    },
    async set(values: Record<string, unknown>) { for (const [k, v] of Object.entries(values)) areas[name].set(k, structuredClone(v)); },
    async remove(keys: string | string[]) { for (const k of typeof keys === "string" ? [keys] : keys) areas[name].delete(k); },
  };
}

beforeEach(() => {
  areas = {session: new Map<string, unknown>([["pair", pair]]), local: new Map()};
  asked = [];
  answer = () => Response.json(late);
  const fetch = async (url: string, init: {headers: Record<string, string>}) => {
    asked.push({url, authorization: init.headers.Authorization});
    return answer();
  };
  health = new Function("chrome", "fetch", source + "\nreturn phoneHealth;")({storage: {session: area("session"), local: area("local")}}, fetch);
});

test("the rules warn from most to least certain", () => {
  const at = now / 1000;
  expect(health.warning(fine, at)).toBeNull();
  expect(health.warning({}, at)).toBeNull();
  expect(health.warning(late, at)).toMatchObject({kind: "checkin", title: "Your iPhone hasn't checked in for 30 hours"});
  expect(health.warning({...late, missed_at: at - 10}, at)?.kind).toBe("missed");
  // A phone that never checks in is only judged by how quiet it is.
  const quiet = {phones: [{id: "a", last_message_at: at - 40 * 3600, checked_in_at: null}], recent_messages_7d: 14, missed_at: null};
  expect(health.warning(quiet, at)).toMatchObject({kind: "quiet", title: "No texts from your iPhone in 40 hours"});
  expect(health.warning({...quiet, recent_messages_7d: 13}, at)).toBeNull();
});

test("the report is read with the pairing token, at most once in ten minutes", async () => {
  expect((await health.refresh(now))?.warning).toMatchObject({kind: "checkin"});
  expect(asked).toEqual([{url: pair.server + "/otp/health", authorization: "Bearer " + pair.token}]);
  expect((await health.current(now))?.kind).toBe("checkin");
  answer = () => Response.json(fine);
  await health.refresh(now + 9 * 60_000);
  expect(asked).toHaveLength(1);
  await health.refresh(now + 10 * 60_000);
  expect(asked).toHaveLength(2);
  expect(await health.current(now + 10 * 60_000)).toBeNull();
});

test("a server fault keeps the last answer and an older server shows nothing", async () => {
  await health.refresh(now);
  answer = () => new Response(null, {status: 503});
  await health.refresh(now + hour);
  expect((await health.current(now + hour))?.kind).toBe("checkin");
  answer = () => { throw Error("offline"); };
  await health.refresh(now + 2 * hour);
  expect((await health.current(now + 2 * hour))?.kind).toBe("checkin");
  answer = () => new Response(null, {status: 404});
  await health.refresh(now + 3 * hour);
  expect(await health.current(now + 3 * hour)).toBeNull();
});

test("a closed warning stays away for a day, unless a different one takes its place", async () => {
  await health.refresh(now);
  await health.dismiss("checkin", now);
  expect(await health.current(now + 23 * hour)).toBeNull();
  expect((await health.current(now + 24 * hour))?.kind).toBe("checkin");
  answer = () => Response.json({...late, missed_at: now / 1000 + hour});
  await health.refresh(now + hour);
  expect((await health.current(now + hour))?.kind).toBe("missed");
});

test("nothing shows while locked, disconnected or for another inbox", async () => {
  await health.refresh(now);
  areas.session.set("locked", true);
  expect(await health.current(now)).toBeNull();
  areas.session.set("locked", false);
  areas.session.set("pair", {...pair, token: "u".repeat(64)});
  expect(await health.current(now)).toBeNull();
  areas.session.delete("pair");
  expect(await health.refresh(now)).toBeNull();
  expect(areas.session.has("phoneHealth")).toBe(false);
});
