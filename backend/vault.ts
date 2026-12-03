import type { Database } from "bun:sqlite";

export function authenticatorVault(db: Database) {
  db.exec(`CREATE TABLE IF NOT EXISTS plus_sessions (
    token_hash TEXT PRIMARY KEY REFERENCES account_sessions(token_hash) ON DELETE CASCADE
  );
  CREATE TABLE IF NOT EXISTS authenticator_vaults (
    owner INTEGER PRIMARY KEY REFERENCES owners(id), revision INTEGER NOT NULL, ciphertext TEXT NOT NULL
  );`);
  const read = db.query<{revision:number,ciphertext:string},[number]>(
    "SELECT revision,ciphertext FROM authenticator_vaults WHERE owner=?");
  const write = db.transaction((owner:number, revision:number, ciphertext:string) => {
    if ((read.get(owner)?.revision ?? 0) !== revision) return false;
    db.run(`INSERT INTO authenticator_vaults VALUES (?,?,?)
      ON CONFLICT(owner) DO UPDATE SET revision=excluded.revision,ciphertext=excluded.ciphertext`,
      [owner,revision+1,ciphertext]);
    return true;
  });
  return async (request:Request, owner:number, tokenHash:string) => {
    if (!db.query("SELECT 1 FROM plus_sessions WHERE token_hash=?").get(tokenHash)) return new Response(null,{status:403});
    const headers = {"Cache-Control":"no-store"};
    if (request.method === "GET") return Response.json(read.get(owner) ?? {revision:0,ciphertext:null},{headers});
    if (request.method !== "PUT") return new Response(null,{status:405,headers:{Allow:"GET, PUT"}});
    const body = await request.json().catch(()=>null);
    if (!Number.isSafeInteger(body?.revision) || body.revision < 0 ||
        typeof body.ciphertext !== "string" || body.ciphertext.length > 500_000 ||
        !/^[A-Za-z0-9+/]{38,}={0,2}$/.test(body.ciphertext)) return new Response(null,{status:400});
    return new Response(null,{status:write.immediate(owner,body.revision,body.ciphertext) ? 204 : 409,headers});
  };
}
