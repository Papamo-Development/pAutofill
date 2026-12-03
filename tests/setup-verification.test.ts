import {expect,test} from "bun:test";
import {setupVerification,testSender,testSubject} from "../backend/setup-verification";
import {readEvent} from "../backend/mail";

test("only the returned test for this alias can complete verification",async()=>{
  let body, time=1000;
  const mock=async (_url, options)=>{body=JSON.parse(options.body);return new Response(null,{status:201});};
  const verify=setupVerification("test",mock as typeof fetch,()=>time);
  const alias="alice@alias.example";
  expect(await verify.start(alias,alias)).toBe(400);
  expect(await verify.start(alias,"user@example.org")).toBe(202);
  expect(body.to).toEqual(["user@example.org"]);
  const event=await readEvent(Buffer.from("From: "+testSender+"\r\nSubject: "+testSubject+"\r\n\r\n"+body.text));
  expect(event?.kind).toBe("setup-code");
  expect(verify.returned("other@alias.example",event!.value,event!.sender)).toBeUndefined();
  const proof=verify.returned(alias,event!.value,event!.sender);
  expect(proof).toHaveLength(48);
  expect(verify.complete(alias,"invalid")).toBe(false);
  expect(verify.complete(alias,proof)).toBe("user@example.org");
  expect(verify.complete(alias,proof)).toBe(false);
  expect(await verify.start(alias,"user@example.org")).toBe(429);
  time+=61000;
  expect(await verify.start(alias,"user@example.org")).toBe(202);
  time+=300001;
  expect(verify.returned(alias,body.text.match(/\d{6}/)[0],testSender)).toBeUndefined();
});

test("a verified Gmail inbox can be followed immediately by Outlook",async()=>{
  let code="";
  const send=async (_url,options)=>{
    code=JSON.parse(options.body).text.match(/\d{6}/)[0];
    return new Response(null,{status:201});
  };
  const verify=setupVerification("test",send as typeof fetch,()=>1000);
  const alias="account@alias.example";
  for(const inbox of ["first@gmail.com","second@outlook.com"]){
    expect(await verify.start(alias,inbox)).toBe(202);
    const forwarded=await readEvent(Buffer.from("From: "+inbox+"\r\nSubject: FW: "+testSubject+"\r\n\r\nYour pAutofill setup code is "+code));
    expect(forwarded?.kind).toBe("setup-code");
    expect(verify.returned(alias,code,"another@example.org")).toBeUndefined();
    const proof=verify.returned(alias,forwarded!.value,forwarded!.sender);
    expect(verify.complete(alias,proof)).toBe(inbox);
    expect(await verify.start(alias,inbox)).toBe(429);
  }
});
