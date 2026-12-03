import {expect,test} from "bun:test";
import {readFileSync} from "node:fs";
import {openRegistry} from "../backend/registry";

const source=readFileSync(new URL("../extension/vault.js",import.meta.url),"utf8");
const vault=new Function(source+";return authVault")();
test("pSMS recovery encrypts a separate account-bound vault and detects modification",async()=>{
  const raw="A".repeat(32);
  const key=await vault.vaultKey(raw,"alice");
  const blob=await vault.seal(key,[]);
  expect(await vault.unseal(await vault.vaultKey(raw,"alice"),blob)).toEqual([]);
  for(const other of [await vault.vaultKey("B".repeat(32),"alice"),await vault.vaultKey(raw,"bob")])
    await expect(vault.unseal(other,blob)).rejects.toThrow();
  await expect(vault.unseal(key,(blob[0]==="A"?"B":"A")+blob.slice(1))).rejects.toThrow();
});

test("sync merges offline changes, propagates removals and preserves conflicting edits on retry",async()=>{
  const row={id:crypto.randomUUID(),uri:"original",sites:[]};
  const base=await vault.hashes([row]);
  expect(await vault.merge([], [row],base)).toEqual([]);
  expect(await vault.merge([row], [],base)).toEqual([]);
  const local={...row,uri:"edited here"},other={...row,uri:"edited there"};
  const both=await vault.merge([local],[other],base);
  expect(both.map(r=>r.uri).sort()).toEqual([local.uri,other.uri].sort());
  expect(await vault.merge([local],both,base)).toEqual(both);
});

test("vault access requires a trusted Plus grant, isolates accounts and rejects stale writes",async()=>{
  const registry=openRegistry(":memory:","example.org",false,"exchange");
  const call=(path,token,method="GET",body?)=>registry.fetch(new Request("https://example.org/v1/"+path,{
    method,headers:{Authorization:"Bearer "+token},body:body && JSON.stringify(body)}));
  const grant=async(subject,plus)=> (await (await call("account/exchange","exchange","POST",{subject,plus})).json()).token;
  try{
    const path="authenticator-vault";
    expect((await call(path,"bad")).status).toBe(401);
    expect((await call(path,await grant("alice",false))).status).toBe(403);
    const token=await grant("alice",true);
    const ciphertext=await vault.seal(await vault.vaultKey("X".repeat(32),"alice"),[]);
    expect((await call(path,token,"PUT",{revision:0,ciphertext})).status).toBe(204);
    expect((await call(path,token,"PUT",{revision:0,ciphertext})).status).toBe(409);
    expect(await (await call(path,token)).json()).toEqual({revision:1,ciphertext});
    expect(await (await call(path,await grant("bob",true))).json()).toEqual({revision:0,ciphertext:null});
  }finally{registry.close();}
});
