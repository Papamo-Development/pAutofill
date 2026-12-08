// Which authenticator entry was used where, to list the likely one first. A context is a page
// origin here (the desktop app uses an app identifier). Local preference data only: it is not
// synced to the vault or over the desktop app bridge, and it holds no secrets.
const totpUsage = (() => {
  const maxContexts = 200, maxIds = 20;
  const newest = ids => Math.max(0, ...Object.values(ids));
  // Returns a new usage object with the use recorded and the oldest contexts and IDs dropped.
  function recordUse(usage, context, id, now) {
    const next = {...usage, [context]:{...usage?.[context], [id]:now}};
    next[context] = Object.fromEntries(Object.entries(next[context]).sort((a,b) => b[1]-a[1]).slice(0, maxIds));
    return Object.fromEntries(Object.entries(next).sort((a,b) => newest(b[1])-newest(a[1])).slice(0, maxContexts));
  }
  // Drop entries that no longer exist, and contexts left empty.
  function forgetMissing(usage, liveIds) {
    const live = new Set(liveIds);
    const next = {};
    for (const [context, ids] of Object.entries(usage ?? {})) {
      const kept = Object.fromEntries(Object.entries(ids).filter(([id]) => live.has(id)));
      if (Object.keys(kept).length) next[context] = kept;
    }
    return next;
  }
  // Used in this context first (most recent first), then linked to it, then the rest by
  // overall recency, then by name.
  function orderEntries(usage, context, entries, linkedIds) {
    const here = usage?.[context] ?? {}, linked = new Set(linkedIds);
    const overall = {};
    for (const ids of Object.values(usage ?? {}))
      for (const [id, time] of Object.entries(ids)) overall[id] = Math.max(overall[id] ?? 0, time);
    return [...entries].sort((a, b) =>
      (here[b.id] ?? 0) - (here[a.id] ?? 0) ||
      Number(linked.has(b.id)) - Number(linked.has(a.id)) ||
      (overall[b.id] ?? 0) - (overall[a.id] ?? 0) ||
      String(a.name ?? "").localeCompare(String(b.name ?? "")));
  }

  const storage = () => (globalThis.browser ?? chrome).storage.local;
  const key = owner => "totpUsage:" + owner;
  async function load(owner) {
    return (await storage().get(key(owner)))[key(owner)] ?? {};
  }
  function change(owner, edit) {
    return navigator.locks.request(key(owner), async () => {
      const before = await load(owner), after = edit(before);
      if (JSON.stringify(before) !== JSON.stringify(after)) await storage().set({[key(owner)]:after});
      return after;
    });
  }
  return {recordUse, orderEntries, forgetMissing, load,
    record:(owner, context, id) => change(owner, usage => recordUse(usage, context, id, Date.now())),
    forget:(owner, liveIds) => change(owner, usage => forgetMissing(usage, liveIds))};
})();
