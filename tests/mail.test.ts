import { expect,test } from "bun:test";
import { readEvent } from "../backend/mail";
import { openRegistry } from "../backend/registry";

test("only unambiguous codes and Google forwarding confirmation URLs are accepted", async()=>{
  const parse = (body:string, from="service@example.com") => readEvent(Buffer.from("From: "+from+"\r\nContent-Type: text/plain\r\n\r\n"+body));
  expect(await parse("Your verification code is 123456")).toEqual({kind:"otp",value:"123456",sender:"service@example.com"});
  expect(await parse("Code: 123456. Code: 543210.")).toBeUndefined();
  expect(await parse("Invoice number 123456")).toBeUndefined();
  const google="forwarding-noreply@google.com", link="https://mail-settings.google.com/mail/vf-example123";
  expect(await parse(link,google)).toEqual({kind:"gmail-confirmation",value:link});
  for (const token of ["%5Bsample_token%5D-signature", "[sample_token]-signature"]) {
    const value = "https://mail-settings.google.com/mail/vf-" + token;
    expect(await parse(value, google)).toEqual({kind:"gmail-confirmation", value});
  }
  expect(await parse(link+".evil.example",google)).toBeUndefined();
  expect(await parse(link)).toBeUndefined();
});

test("only the online alias listener receives a decryptable envelope; offline mail is never replayed",async()=>{
  const db=openRegistry(":memory:","alias.example");
  const abort=new AbortController();
  try {
    const a=db.issue(), b=db.issue(), site="https://a.example";
    const post=(token:string,path:string,body:object)=>db.fetch(new Request("http://local/v1/"+path,{
      method:"POST",headers:{authorization:"Bearer "+token},body:JSON.stringify(body),signal:abort.signal
    }));
    const {address}=await (await post(a,"aliases",{origin:site})).json();
    const pair=await crypto.subtle.generateKey({name:"RSA-OAEP",modulusLength:2048,publicExponent:new Uint8Array([1,0,1]),hash:"SHA-256"},false,["unwrapKey","wrapKey"]);
    const publicKey=Buffer.from(await crypto.subtle.exportKey("spki",pair.publicKey)).toString("base64");
    expect((await post(b,"listen",{origin:site,publicKey})).status).toBe(404);
    await db.deliver(address,{kind:"otp",value:"000000"});
    const response=await post(a,"listen",{origin:site,publicKey});
    const reader=response.body!.pipeThrough(new TextDecoderStream()).getReader();
    expect((await reader.read()).value).toBe("\n");
    await db.deliver(address,{kind:"otp",value:"123456"});
    const {value}=await reader.read();
    const packet=JSON.parse(value!);
    expect(Object.keys(packet).sort()).toEqual(["cipher","iv","key"]);
    const bytes=(s:string)=>Buffer.from(s,"base64");
    const aes=await crypto.subtle.unwrapKey("raw",bytes(packet.key),pair.privateKey,"RSA-OAEP","AES-GCM",false,["decrypt"]);
    const clear=await crypto.subtle.decrypt({name:"AES-GCM",iv:bytes(packet.iv)},aes,bytes(packet.cipher));
    expect(JSON.parse(new TextDecoder().decode(clear)).value).toBe("123456");
    abort.abort();
    expect((await reader.read()).done).toBe(true);
  } finally { abort.abort(); db.close(); }
});

test("setup replays a missed confirmation and Finish deletes it", async () => {
  const db = openRegistry(":memory:", "alias.example");
  const owner = db.issue();
  const origin = "https://site.example";
  const key = await crypto.subtle.generateKey({name:"RSA-OAEP", modulusLength:2048,
    publicExponent:new Uint8Array([1,0,1]), hash:"SHA-256"}, true, ["wrapKey","unwrapKey"]);
  const publicKey = Buffer.from(await crypto.subtle.exportKey("spki",key.publicKey)).toString("base64");
  const post = (path:string, token = owner, signal?:AbortSignal) => db.fetch(new Request("http://local/v1/"+path, {
    method:"POST", headers:{Authorization:"Bearer "+token}, body:JSON.stringify({origin,publicKey,onboarding:true}),signal
  }));
  const start = async () => {
    const controller = new AbortController();
    const reader = (await post("listen",owner,controller.signal)).body!.getReader();
    await reader.read(); // Initial heartbeat
    return {reader,controller};
  };
  try {
    const {address} = await (await post("aliases")).json();
    (await start()).controller.abort();
    await db.deliver(address,{kind:"gmail-confirmation",value:"https://mail.google.com/mail/vf-test"});
    expect((await post("setup/finish",db.issue())).status).toBe(404);
    const replay = await start();
    expect(JSON.parse(new TextDecoder().decode((await replay.reader.read()).value)).cipher).toBeTruthy();
    replay.controller.abort();
    expect((await post("setup/finish")).status).toBe(204);
    const cleared = await start();
    const next = cleared.reader.read();
    await Bun.sleep(40);
    cleared.controller.abort();
    expect((await next).done).toBe(true);
  } finally { db.close(); }
});
