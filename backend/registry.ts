import { authenticatorVault } from "./vault";
import { setupVerification } from "./setup-verification";
import { liveDelivery } from "./delivery";
import { Database } from "bun:sqlite";
import { createHash, randomBytes, timingSafeEqual } from "node:crypto";

function digest(value: string) {
  return createHash("sha256").update(value).digest("hex");
}

export function openRegistry(path: string, domain: string, hostedEnrollment = false, exchangeKey = "", verification = setupVerification(process.env.RESEND_API_KEY ?? "")) {
  if (domain.length > 253 || !/^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/i.test(domain))
    throw new Error("Set PAUTOFILL_MAIL_DOMAIN to the alias domain.");
  const db = new Database(path, { create: true });
  db.exec(`PRAGMA foreign_keys=ON;
    PRAGMA busy_timeout=5000;
    CREATE TABLE IF NOT EXISTS owners (id INTEGER PRIMARY KEY, token_hash TEXT NOT NULL UNIQUE);
    CREATE TABLE IF NOT EXISTS accounts (subject TEXT PRIMARY KEY, owner INTEGER UNIQUE NOT NULL REFERENCES owners(id));
    CREATE TABLE IF NOT EXISTS account_sessions (token_hash TEXT PRIMARY KEY, owner INTEGER NOT NULL REFERENCES owners(id), expires INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS browser_owners (owner INTEGER PRIMARY KEY REFERENCES owners(id));
    CREATE TABLE IF NOT EXISTS aliases (
      owner INTEGER NOT NULL REFERENCES owners(id), origin TEXT NOT NULL,
      address TEXT NOT NULL UNIQUE, PRIMARY KEY(owner, origin)
    );`);
  const vault = authenticatorVault(db);
  const byOrigin = db.query<{address: string}, [number, string]>(
    "SELECT address FROM aliases WHERE owner=? AND origin=?");
  const reserve = db.transaction((owner: number, origin: string) => {
    const existing = byOrigin.get(owner, origin);
    if (existing) return existing;
    if (db.query("SELECT 1 FROM browser_owners WHERE owner=?").get(owner) &&
        db.query<{n:number}, [number]>("SELECT COUNT(*) AS n FROM aliases WHERE owner=?").get(owner)!.n >= 64) return null;
    const address = randomBytes(18).toString("hex") + "@" + domain.toLowerCase();
    db.run("INSERT INTO aliases(owner, origin, address) VALUES (?, ?, ?)", [owner, origin, address]);
    return { address };
  });
  const enroll = db.transaction(() => {
    const token = randomBytes(32).toString("hex");
    const inserted = db.run("INSERT INTO owners(token_hash) VALUES (?)", [digest(token)]);
    db.run("INSERT INTO browser_owners(owner) VALUES (?)", [inserted.lastInsertRowid]);
    return token;
  });
  const exchange = db.transaction((subject: string, plus: boolean) => {
    let owner = db.query<{id:number},[string]>("SELECT owner AS id FROM accounts WHERE subject=?").get(subject);
    if (!owner) {
      const record = db.run("INSERT INTO owners(token_hash) VALUES (?)",[digest(randomBytes(32).toString("hex"))]);
      owner = {id:Number(record.lastInsertRowid)};
      db.run("INSERT INTO accounts(subject,owner) VALUES (?,?)",[subject,owner.id]);
    }
    const token = randomBytes(32).toString("hex");
    const expires = Date.now()+86400000;
    db.run("DELETE FROM account_sessions WHERE expires<=?",[Date.now()]);
    db.run("INSERT INTO account_sessions VALUES (?,?,?)",[digest(token),owner.id,expires]);
    if (plus) db.run("INSERT INTO plus_sessions VALUES (?)",[digest(token)]);
    return {token,expires,plus};
  });
  const delivery = liveDelivery();
  return {
    hasAlias: (address: string) => !!db.query("SELECT 1 FROM aliases WHERE address=?").get(address),
    async deliver(address: string, event: Parameters<typeof delivery.deliver>[1]) {
      if (event.kind === "setup-code") {
        const proof = verification.returned(address,event.value,event.sender);
        if (proof) await delivery.deliver(address,{...event,proof});
      } else await delivery.deliver(address,event);
    },
    close() { delivery.close(); db.close(); },
    issue() {
      const token = randomBytes(32).toString("hex");
      db.run("INSERT INTO owners(token_hash) VALUES (?)", [digest(token)]);
      return token;
    },
    async fetch(request: Request) {
      const { pathname } = new URL(request.url);
      if (pathname === "/healthz" && request.method === "GET") return new Response("ok");
      if (pathname === "/v1/account/exchange" && request.method === "POST") {
        const auth = request.headers.get("authorization") ?? "";
        if (!exchangeKey || !timingSafeEqual(Buffer.from(digest(auth)),Buffer.from(digest("Bearer "+exchangeKey))))
          return new Response(null,{status:401});
        const body = await request.json().catch(()=>null);
        if (typeof body?.subject !== "string" || !/^[a-zA-Z0-9_-]{1,128}$/.test(body.subject)) return new Response(null,{status:400});
        return Response.json(exchange.immediate(body.subject, body.plus === true),{headers:{"Cache-Control":"no-store"}});
      }
      if (pathname === "/v1/browser" && hostedEnrollment && request.method === "POST")
        return Response.json({token:enroll.immediate()}, {status:201,headers:{"Cache-Control":"no-store"}});
      if (pathname !== "/v1/authenticator-vault" && pathname !== "/v1/aliases" && pathname !== "/v1/listen" && pathname !== "/v1/setup/finish" && pathname !== "/v1/setup/test" && pathname !== "/v1/setup/verify") return new Response(null, { status: 404 });
      if (pathname !== "/v1/authenticator-vault" && request.method !== "POST") return new Response(null, { status: 405, headers: { Allow: "POST" } });
      const token = /^Bearer ([0-9a-f]{64})$/.exec(request.headers.get("authorization") ?? "")?.[1];
      const session = token && db.query<{id:number,expires:number},[string,number]>("SELECT owner AS id,expires FROM account_sessions WHERE token_hash=? AND expires>?").get(digest(token),Date.now());
      const owner = session || token && db.query<{id: number}, [string]>("SELECT id FROM owners WHERE token_hash=?").get(digest(token));
      if (!owner) return new Response(null, { status: 401 });
      if (pathname === "/v1/authenticator-vault") return session && token ? vault(request,session.id,digest(token)) : new Response(null,{status:403});
      if (pathname === "/v1/setup/test" || pathname === "/v1/setup/verify") {
        if (!session) return new Response(null,{status:403});
        const alias = byOrigin.get(owner.id,"account");
        if (!alias) return new Response(null,{status:404});
        const input = await request.json().catch(()=>null);
        if (pathname.endsWith("/test")) return new Response(null,{status:await verification.start(alias.address,input?.email)});
        const email = verification.complete(alias.address,input?.proof);
        if (!email) return new Response(null,{status:409});
        delivery.finish(alias.address);
        return Response.json({email},{headers:{"Cache-Control":"no-store"}});
      }
      let onboarding = false;
      let publicKey: unknown;
      let origin: string;
      try {
        const body = await request.json();
        publicKey = body.publicKey;
        onboarding = body.onboarding === true;
        if (body.scope === "account" && session) {
          origin = "account";
        } else {
        if (session) throw Error();
        const url = new URL(body.origin);
        if (url.protocol !== "https:" || url.origin !== body.origin) throw Error();
        origin = url.origin;
        }
      } catch {
        return new Response("Expected a canonical HTTPS origin", { status: 400 });
      }
      if (pathname === "/v1/setup/finish") {
        const alias = byOrigin.get(owner.id, origin);
        if (!alias) return new Response(null, {status:404});
        delivery.finish(alias.address);
        return new Response(null, {status:204});
      }
      if (pathname === "/v1/listen") {
        const alias = byOrigin.get(owner.id, origin);
        return alias ? delivery.listen(alias.address, publicKey, session ? AbortSignal.any([request.signal,AbortSignal.timeout(Math.max(1,session.expires-Date.now()))]) : request.signal, onboarding) : new Response(null, {status:404});
      }
      const alias = reserve.immediate(owner.id, origin);
      if (!alias) return new Response(null,{status:429});
      return Response.json(alias, { headers: { "Cache-Control": "no-store" } });
    }
  };
}
