// This script is loaded only by trusted extension pages.
const recentCodes = (() => {
  const storage = (globalThis.browser ?? chrome).storage.session;
  const key = "recentCodes";
  const retention = 10 * 60_000;
  // Older rows only stored the end of the receiver's five-minute suggestion window.
  const receivedTime = row => row.receivedAt ?? row.expires - 300_000;
  async function update(change) {
    return navigator.locks.request(key, async () => {
      const data = await storage.get([key, "recentClearedAt"]);
      const cutoff = Date.now() - retention;
      const before = data[key] ?? [];
      const cleared = Object.fromEntries(Object.entries(data.recentClearedAt ?? {}).filter(([,time]) => time > cutoff));
      const fresh = row => row.receivedAt > cutoff && row.receivedAt > (cleared[row.owner] ?? 0);
      const normalized = before.map(row => ({...row, receivedAt:receivedTime(row)}));
      const rows = change(normalized.filter(fresh), cleared).filter(fresh)
        .sort((a,b) => b.receivedAt-a.receivedAt).slice(0,20);
      const patch = {};
      if (JSON.stringify(before) !== JSON.stringify(rows)) patch[key] = rows;
      if (JSON.stringify(data.recentClearedAt ?? {}) !== JSON.stringify(cleared)) patch.recentClearedAt = cleared;
      if (Object.keys(patch).length) await storage.set(patch);
      return rows;
    });
  }
  return {
    retention,
    list: () => update(rows => rows),
    forget: owner => update(rows => rows.filter(row => row.owner !== owner)),
    clear: owners => update((rows, cleared) => {
      for (const owner of owners) cleared[owner] = Date.now();
      return rows;
    }),
    add: incoming => update(rows => {
      for (const item of incoming) {
        const row = {...item, receivedAt:receivedTime(item)};
        // Email codes may hold letters ("ab12cd34"); every code has a digit.
        if (!/^(?=[A-Za-z]*\d)[A-Za-z0-9]{4,8}$/.test(row.code) || !Number.isFinite(row.receivedAt) || !Number.isFinite(row.expires)) continue;
        // The setup tab and the desktop app can both deliver one email; they may name its sender differently.
        const same = rows.find(other => other.owner === row.owner && other.source === row.source && other.code === row.code &&
          (other.label === row.label || (row.source === "Email" && Math.abs(other.expires - row.expires) < 60_000)));
        if (!same) rows.push(row);
        else if (row.receivedAt > same.receivedAt) Object.assign(same,row,{inbox:row.inbox ?? same.inbox});
        else same.inbox ??= row.inbox;
      }
      return rows;
    })
  };
})();

// Whether an authenticator is named after a site, as an account added from a QR code ("GitHub:ana")
// is for github.com before it is first used there. The site's name is the label before its
// suffix: "github" for github.com, "bbc" for www.bbc.co.uk.
function namedAfterSite(origin) {
  const parts = new URL(origin).hostname.split(".");
  let i = parts.length - 2;
  if (parts.length >= 3 && parts.at(-1).length === 2 && /^(co|com|net|org|gov|edu|ac|or|ne)$/.test(parts[i])) i--;
  const plain = text => String(text ?? "").toLowerCase().replace(/[^a-z0-9]/g, "");
  const brand = plain(parts[i]);
  return entry => brand.length >= 3 && plain(entry.name).includes(brand);
}
