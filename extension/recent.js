// This script is loaded only by trusted extension pages.
const recentCodes = (() => {
  const storage = (globalThis.browser ?? chrome).storage.session;
  const key = "recentCodes";
  async function update(change) {
    return navigator.locks.request(key, async () => {
      const before = (await storage.get(key))[key] ?? [];
      const rows = change(before.filter(row => row.expires > Date.now()))
        .sort((a,b) => b.expires-a.expires).slice(0,20);
      if (JSON.stringify(before) !== JSON.stringify(rows)) await storage.set({[key]:rows});
      return rows;
    });
  }
  return {
    list: () => update(rows => rows),
    forget: owner => update(rows => rows.filter(row => row.owner !== owner)),
    add: incoming => update(rows => {
      for (const row of incoming) {
        if (!/^\d{4,8}$/.test(row.code) || !Number.isFinite(row.expires) || row.expires <= Date.now()) continue;
        const same = rows.find(other => other.owner === row.owner && other.source === row.source &&
          other.label === row.label && other.code === row.code);
        if (same) same.expires = Math.max(same.expires,row.expires);
        else rows.push(row);
      }
      return rows;
    })
  };
})();
