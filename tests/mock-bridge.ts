// A stand-in for the pAutofill desktop app's bridge listener, for tests and for trying the
// extension by hand. Not shipped. Run `bun tests/mock-bridge.ts` to listen on 127.0.0.1:47835
// and approve every connection request after two seconds.
type Row = {id: string; uri: string; sites: string[]};

export function startMockBridge({port = 0, approveAfter = 0}: {port?: number; approveAfter?: number} = {}) {
  const tokens = new Set<string>();
  const asks = new Map<string, {status: "pending" | "approved" | "denied"; token?: string}>();
  const vaults = new Map<string, {revision: number; entries: Row[]}>();
  const streams = new Set<ReadableStreamDefaultController<Uint8Array>>();
  const encoder = new TextEncoder();
  const state = {session: {pair: null, account: null} as {pair: unknown; account: unknown}, puts: [] as unknown[], conflictNext: 0};
  const hex = (bytes: number) => Array.from(crypto.getRandomValues(new Uint8Array(bytes)), b => b.toString(16).padStart(2, "0")).join("");
  const json = (body: unknown, status = 200) => Response.json(body, {status});
  const vault = (owner: string) => vaults.get(owner) ?? {revision: 0, entries: []};
  function send(event: string, data?: unknown) {
    const frame = "event: " + event + "\n" + (data === undefined ? "" : "data: " + JSON.stringify(data) + "\n") + "\n";
    for (const stream of streams) stream.enqueue(encoder.encode(frame));
  }
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port,
    idleTimeout: 0,
    async fetch(request) {
      // The real app also refuses web page origins.
      const origin = request.headers.get("origin");
      if (origin && !/^(chrome-extension|moz-extension|safari-web-extension):\/\//.test(origin)) return new Response(null, {status: 403});
      const url = new URL(request.url), path = url.pathname;
      if (path === "/.well-known/pautofill") return json({service: "pautofill", version: "0.0.0-mock"});
      if (path === "/v1/connect" && request.method === "POST") {
        const id = hex(16);
        asks.set(id, {status: "pending"});
        if (approveAfter) setTimeout(() => approve(id), approveAfter);
        return json({id}, 201);
      }
      const ask = /^\/v1\/connect\/([0-9a-f]{32})$/.exec(path);
      if (ask) {
        const entry = asks.get(ask[1]);
        if (!entry || entry.status === "denied") return new Response(null, {status: 404});
        if (entry.status === "pending") return json({status: "pending"});
        asks.delete(ask[1]);
        return json({status: "approved", token: entry.token});
      }
      const bearer = /^Bearer ([0-9a-f]{64})$/.exec(request.headers.get("authorization") ?? "")?.[1];
      if (!bearer || !tokens.has(bearer)) return new Response(null, {status: 401});
      if (path === "/v1/session") {
        if (request.method === "GET") return json(state.session);
        if (request.method === "PUT") {
          const body = await request.json();
          state.puts.push(body);
          state.session = body;
          return new Response(null, {status: 204});
        }
      }
      if (path === "/v1/authenticators") {
        const owner = url.searchParams.get("owner") ?? "";
        if (request.method === "GET") return json(vault(owner));
        if (request.method === "PUT") {
          const body = await request.json();
          const current = vault(owner);
          if (state.conflictNext > 0) {
            state.conflictNext--;
            current.revision++;
            vaults.set(owner, current);
            return json(current, 409);
          }
          if (body.revision !== current.revision) return json(current, 409);
          vaults.set(owner, {revision: current.revision + 1, entries: body.entries});
          return json({revision: current.revision + 1});
        }
      }
      if (path === "/v1/events") {
        let controller!: ReadableStreamDefaultController<Uint8Array>;
        const body = new ReadableStream<Uint8Array>({
          start(c) { controller = c; streams.add(c); c.enqueue(encoder.encode("event: ready\n\n")); },
          cancel() { streams.delete(controller); },
        });
        return new Response(body, {headers: {"content-type": "text/event-stream", "cache-control": "no-store"}});
      }
      return new Response(null, {status: 404});
    },
  });
  function approve(id?: string) {
    for (const [key, entry] of asks) if ((!id || key === id) && entry.status === "pending") {
      entry.status = "approved";
      entry.token = hex(32);
      tokens.add(entry.token);
    }
  }
  return {
    url: "http://127.0.0.1:" + server.port,
    state,
    approve,
    deny: () => { for (const entry of asks.values()) entry.status = "denied"; },
    revokeAll: () => tokens.clear(),
    setVault: (owner: string, entries: Row[]) => vaults.set(owner, {revision: vault(owner).revision + 1, entries}),
    vault,
    send,
    streams: () => streams.size,
    stop: () => { for (const s of streams) try { s.close(); } catch {} server.stop(true); },
  };
}

if (import.meta.main) {
  const mock = startMockBridge({port: 47835, approveAfter: 2000});
  console.log("Mock pAutofill bridge on " + mock.url + "; connection requests are approved after 2 s.");
  console.log("Type `email 123456` to send an email code event, `auth` or `session` to send a change event.");
  for await (const line of console) {
    const [command, value] = line.trim().split(/\s+/);
    if (command === "email" && /^(?=[A-Za-z]*\d)[A-Za-z0-9]{4,8}$/.test(value ?? "")) mock.send("email", {code: value, expires: Date.now() + 300000, sender: "mock"});
    else if (command === "auth") mock.send("authenticators");
    else if (command === "session") mock.send("session");
  }
}
