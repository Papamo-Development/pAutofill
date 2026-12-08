import {expect, test} from "bun:test";
import {readFileSync} from "node:fs";

const {totpUsage} = new Function(readFileSync(new URL("../extension/usage.js", import.meta.url), "utf8") + "\nreturn {totpUsage};")();
const {recordUse, orderEntries, forgetMissing} = totpUsage;
const site = "https://bank.example";

test("recording a use keeps the newest 20 IDs per site and the newest 200 sites", () => {
  let usage = {};
  for (let i = 0; i < 25; i++) usage = recordUse(usage, site, "id" + i, 1000 + i);
  expect(Object.keys(usage[site])).toHaveLength(20);
  expect(usage[site].id0).toBeUndefined();
  expect(usage[site].id24).toBe(1024);
  for (let i = 0; i < 205; i++) usage = recordUse(usage, "https://s" + i + ".example", "x", 2000 + i);
  expect(Object.keys(usage)).toHaveLength(200);
  expect(usage[site]).toBeUndefined();
  expect(usage["https://s204.example"]).toEqual({x: 2204});
  // The input is not changed.
  const before = {[site]: {a: 1}};
  recordUse(before, site, "b", 2);
  expect(before).toEqual({[site]: {a: 1}});
});

test("entries used on this site come first, then linked ones, then overall recency, then name", () => {
  const entries = ["Zed", "Alpha", "Linked B", "Linked A", "Used here", "Used elsewhere"].map(name => ({id: name, name}));
  let usage = {};
  usage = recordUse(usage, "https://other.example", "Used elsewhere", 50);
  usage = recordUse(usage, "https://other.example", "Linked B", 40);
  usage = recordUse(usage, site, "Used here", 10);
  const ordered = orderEntries(usage, site, entries, ["Linked A", "Linked B"]);
  expect(ordered.map((e: {name: string}) => e.name)).toEqual(["Used here", "Linked B", "Linked A", "Used elsewhere", "Alpha", "Zed"]);
  // A newer use here moves an entry ahead of an older one.
  usage = recordUse(usage, site, "Zed", 60);
  expect(orderEntries(usage, site, entries, [])[0].name).toBe("Zed");
  expect(orderEntries({}, site, entries, []).map((e: {name: string}) => e.name)[0]).toBe("Alpha");
});

test("removed entries are dropped from usage", () => {
  const usage = {[site]: {a: 1, b: 2}, "https://x.example": {b: 3}};
  expect(forgetMissing(usage, ["a"])).toEqual({[site]: {a: 1}});
});
