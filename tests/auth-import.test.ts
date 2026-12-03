import {expect, test} from "bun:test";
import {readFileSync} from "node:fs";

const scripts = ["totp.js", "import-totp.js"].map(file =>
  readFileSync(new URL("../extension/" + file, import.meta.url), "utf8")
).join("\n");
const {importTotp, portableTotpUri, authenticator} = new Function(
  scripts + "\nreturn {importTotp, portableTotpUri, authenticator};"
)();
const key = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

test("portable links preserve account title and RFC 6238 code parameters", async () => {
  const uri = "otpauth://totp/Work%20account?secret=" + key + "&digits=8&period=30";
  const {entries:[original]} = await importTotp(uri, "", true);
  const {entries:[copy]} = await importTotp(await portableTotpUri(original), "");
  expect(copy.name).toBe("Work account");
  expect((await authenticator.generate(copy, 59000)).code).toBe("94287082");
  expect(copy.key.extractable).toBe(false);
});

test("decrypted backups import only TOTP fields", async () => {
  const fixtures = [
    {db:{entries:[{type:"totp",name:"Work",info:{secret:key}}]}},
    {services:[{name:"Work",secret:key,otp:{tokenType:"TOTP"}}]},
    {items:[{name:"Work",login:{totp:key}}]},
    [{type:"TOTP",label:"Work",secret:key}],
    {accounts:[{vaults:[{items:[{overview:{title:"Work"},details:{sections:[{fields:[{value:{totp:key}}]}]}}]}]}]}
  ];
  for (const fixture of fixtures) {
    const {entries} = await importTotp(JSON.stringify(fixture), "");
    expect(entries).toHaveLength(1);
    expect((await authenticator.generate(entries[0],59000)).code).toBe("287082");
  }
  const csv = 'name,notes,login_totp\n"Team, work","line 1\nline 2",' + key;
  expect((await importTotp(csv,"")).entries[0].name).toBe("Team, work");
});

test("Google transfers import multiple TOTP accounts", async () => {
  const secret = Buffer.from("12345678901234567890");
  const entry = Buffer.concat([Buffer.from([10,20]),secret,Buffer.from([18,1,65,48,2])]);
  const record = Buffer.concat([Buffer.from([10,entry.length]),entry]);
  const payload = Buffer.concat([record,record]).toString("base64");
  const {entries} = await importTotp("otpauth-migration://offline?data="+encodeURIComponent(payload),"");
  expect(entries).toHaveLength(2);
  expect((await authenticator.generate(entries[1],59000)).code).toBe("287082");
});
