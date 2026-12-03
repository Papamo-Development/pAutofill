import { expect, test } from "bun:test";
import { openRegistry } from "../backend/registry";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

test("reservations are authenticated, site-specific, isolated and reusable after restart", async () => {
  const dir = mkdtempSync(join(tmpdir(), "pautofill-"));
  const open = () => openRegistry(join(dir, "db"), "alias.example");
  let registry = open();
  const reserve = (token: string, origin: string) => registry.fetch(new Request("http://localhost/v1/aliases", {
    method: "POST", headers: { authorization: "Bearer " + token }, body: JSON.stringify({ origin })
  }));
  try {
    const a = registry.issue(), b = registry.issue();
    const site = "https://shop.example";
    expect((await reserve("unknown", site)).status).toBe(401);
    expect((await reserve(a, site + "/private")).status).toBe(400);
    const address = async (token: string, origin: string) => (await (await reserve(token, origin)).json()).address;
    const first = await address(a, site);
    expect(first).toMatch(/^[a-f0-9]{36}@alias\.example$/);
    expect(await address(b, site)).not.toBe(first);
    expect(await address(a, "https://another.example")).not.toBe(first);
    registry.close();
    registry = open();
    expect(await address(a, site)).toBe(first);
  } finally {
    registry.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("browser enrollment is opt-in and isolates each installation",async()=>{
  for(const enabled of [false,true]){
    const db=openRegistry(":memory:","alias.example",enabled);
    try {
      const enroll=()=>db.fetch(new Request("https://api.example/v1/browser",{method:"POST"}));
      const response=await enroll();
      expect(response.status).toBe(enabled?201:404);
      if(enabled){
        const {token}=await response.json();
        expect(token).toMatch(/^[a-f0-9]{64}$/);
        expect((await (await enroll()).json()).token).not.toBe(token);
      }
    }finally{db.close();}
  }
});

test("Papamo exchange requires server authentication and gives returning accounts the same alias",async()=>{
  const key="test-service-key",db=openRegistry(":memory:","test.example",false,key);
  const post=(path:string,token:string,data:object)=>db.fetch(new Request("https://receiver.test/v1/"+path,{method:"POST",headers:{authorization:"Bearer "+token},body:JSON.stringify(data)}));
  try{
    expect((await post("account/exchange","invalid",{subject:"first"})).status).toBe(401);
    const grant=async(subject:string)=>(await (await post("account/exchange",key,{subject})).json()).token;
    const address=async(token:string)=>(await (await post("aliases",token,{scope:"account"})).json()).address;
    const first=await grant("first"), second=await grant("first");
    expect(first).not.toBe(second);
    expect(await address(first)).toBe(await address(second));
    expect(await address(first)).not.toBe(await address(await grant("other")));
    expect((await post("aliases",first,{origin:"https://test.example"})).status).toBe(400);
    expect((await post("aliases",db.issue(),{scope:"account"})).status).toBe(400);
  }finally{db.close();}
});
