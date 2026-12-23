// Produces fixture.json from the extension's own JavaScript so the Rust port in
// desktop/core is tested against the same bytes. Run from the repository root:
//   bun desktop/core/tests/vectors/generate.mjs
// The output contains only throwaway test keys.
import {readFileSync, writeFileSync} from "node:fs";

const read = file => readFileSync(new URL("../../../../extension/" + file, import.meta.url), "utf8");
const fixedIv = Uint8Array.from({length: 12}, (_, i) => i + 1);
// vault.js draws its IV from crypto.getRandomValues; a fixed one makes the sealed item reproducible.
const fakeCrypto = {
  subtle: crypto.subtle,
  randomUUID: () => crypto.randomUUID(),
  getRandomValues: array => { array.set(fixedIv.subarray(0, array.length)); return array; },
};
const {authenticator, portableTotpUri, authVault, unboundCode, extractSuggestion, decryptEmailEvent, phoneHealth} = new Function(
  "crypto",
  [read("totp.js"), read("vault.js"), read("match.js"), read("envelope.js"), read("health.js")].join("\n") +
    "\nreturn {authenticator, portableTotpUri, authVault, unboundCode, extractSuggestion, decryptEmailEvent, phoneHealth};",
)(fakeCrypto);

const b64 = bytes => btoa(String.fromCharCode(...new Uint8Array(bytes)));
const hex = bytes => Array.from(new Uint8Array(bytes), b => b.toString(16).padStart(2, "0")).join("");
const base32 = bytes => {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let buffer = 0, bits = 0, out = "";
  for (const byte of bytes) {
    buffer = (buffer << 8) | byte; bits += 8;
    while (bits >= 5) { bits -= 5; out += alphabet[(buffer >>> bits) & 31]; }
  }
  if (bits) out += alphabet[(buffer << (5 - bits)) & 31];
  return out;
};
const outcome = async run => {
  try { return {ok: await run()}; }
  catch (error) { return {error: error?.constructor?.name === "AuthenticatorInputError" ? error.message : "malformed"}; }
};
const describe = async entry => ({
  name: entry.name, digits: entry.digits, period: entry.period,
  algorithm: entry.key.algorithm.hash.name.replace("-", ""),
  secret: hex(await crypto.subtle.exportKey("raw", entry.key)),
  uri: await portableTotpUri(entry),
});

// TOTP
const rfc = {
  SHA1: base32(new TextEncoder().encode("12345678901234567890")),
  SHA256: base32(new TextEncoder().encode("12345678901234567890123456789012")),
  SHA512: base32(new TextEncoder().encode("1234567890123456789012345678901234567890123456789012345678901234")),
};
const parseCases = [
  "otpauth://totp/Work%20account?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8&period=30",
  "otpauth://totp/Example:alice@google.com?secret=JBSWY3DPEHPK3PXP&issuer=Example",
  "otpauth://totp/x?secret=jbswy3dpehpk3pxp==",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&algorithm=sha256&digits=7",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&algorithm=Sha512&period=60",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&algorithm=md5",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=%207%20",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=0x8",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=8.0",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=6e0",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=abc",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=9",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=1e3",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=3600",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=3601",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=0",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=30.5",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=Infinity",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=0b11110",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=-30",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=+30",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=.5e2",
  "otpauth://totp/?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/%20%20?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/%20Padded%20?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/My Name?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/Caf%C3%A9%20%E2%9C%93?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/Issuer:acct/extra?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/a/../b?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/%E0%A4%A?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/%FF?secret=JBSWY3DPEHPK3PXP",
  "otpauth://hotp/x?secret=JBSWY3DPEHPK3PXP",
  "otpauth://TOTP/x?secret=JBSWY3DPEHPK3PXP",
  "otpauth://u:p@totp/x?secret=JBSWY3DPEHPK3PXP",
  "otpauth://u@totp/x?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp:99/x?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/x?secret=AB+CD",
  "otpauth://totp/x?secret=A",
  "otpauth://totp/x?secret=AB",
  "otpauth://totp/x?secret=ABC1",
  "otpauth://totp/x",
  "otpauth://totp/x?secret=AAAA&secret=BBBB",
  "otpauth://totp/x?secret=" + "A".repeat(1024),
  "otpauth://totp/x?secret=" + "A".repeat(1025),
  "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQ%3D%3D%3D",
  "otpauth://totp/x?secret=MZXW6%3DYTB",
  "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP#frag",
  "otpauth://totp/Name%2FWith%3FChars%23?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/emoji%F0%9F%98%80?secret=JBSWY3DPEHPK3PXP",
  "otpauth://totp/x?secret=%C3%9FAA",
  "http://totp/x?secret=JBSWY3DPEHPK3PXP",
  "not a url",
  "otpauth://totp/SHA1?secret=" + rfc.SHA1 + "&digits=8&algorithm=SHA1",
  "otpauth://totp/SHA256?secret=" + rfc.SHA256 + "&digits=8&algorithm=SHA256",
  "otpauth://totp/SHA512?secret=" + rfc.SHA512 + "&digits=8&algorithm=SHA512",
];
const times = [0, 59000, 1111111109000, 1111111111000, 1234567890000, 2000000000000, 20000000000000, 29999, 30000, -1, -30001];
const totpParse = [];
for (const input of parseCases) {
  const result = await outcome(() => authenticator.parse(input, true));
  if (result.ok) {
    const entry = result.ok;
    const codes = [];
    for (const time of times) codes.push({time, ...await authenticator.generate(entry, time)});
    totpParse.push({input, ok: {...await describe(entry), codes}});
  } else totpParse.push({input, error: result.error});
}
const inputCases = [
  ["GEZD GNBV GY3T QOJQ", "Work"],
  ["jbswy3dpehpk3pxp====", "Title with spaces/and?chars#&='!()*~"],
  ["  otpauth://totp/x?secret=AA  ", ""],
  ["OTPAUTH://totp/x?secret=AA", ""],
  ["otpauth:/totp/x?secret=AA", "t"],
  ["A", "t"],
  ["ABC", ""],
  ["ABC", "   "],
  ["ABC=1", "t"],
  ["ABC==", "Café ✓"],
  ["ab\tc\nd", "tabs"],
  ["ABCD", "%41"],
];
const totpInput = [];
for (const [value, title] of inputCases) {
  const result = await outcome(() => authenticator.parseInput(value, title, true));
  totpInput.push({value, title, ...(result.ok ? {ok: await describe(result.ok)} : {error: result.error})});
}
const originCases = ["example.com", "  https://Example.COM  ", "http://x.com", "https://a.com/path", "https://a.com/",
  "https://a.com/?", "https://a.com/#", "https://a.com?x=1", "https://u@a.com", "https://u:p@a.com", "https://a.com:443",
  "https://a.com:8443", "bücher.de", "", "https://", "ftp://a.com", "a b", "localhost", "1.2.3.4", "https://[::1]",
  "HTTPS://A.COM", "example.com/", "example.com/x", "https://a.com/%2e", "https://a.com/.", "https://a..com", "*.com"];
const origin = originCases.map(input => {
  try { return {input, ok: authenticator.origin(input)}; }
  catch (error) { return {input, error: error.message}; }
});

// SMS matching
const bodies = [
  "Your GCash verification code is 482913. Do not share it.",
  "123456 is your Google verification code",
  "Use code 492-118 to sign in",
  "Your OTP: 7781",
  "Sign in to Example\n@example.com #602913",
  "您的验证码是 552031",
  "Your code expires at 10:45. Code: 30219",
  "Your balance is $1500 as of today",
  "Call me at +639605659389 later",
  "Meet at 1800 hours",
  "Your verification amount is 1,500.00",
  "Your login code is 1234 5678",
  "Your login code is 123 456",
  "Code 12345678901",
  "Your code is 123456. Ref 654321",
  "Your code 1234, or 5678",
  "verification 4567 4567",
  "Security alert: 50% off 1234",
  "Your PIN is 9876%",
  "Code: 1234.5",
  "Code: #1234",
  "Code 12/34/5678",
  "Your one-time password 445566",
  "Your one time password\t\n445566",
  "SIGN-IN CODE 778899",
  "authentication token 112233 expires 10/12",
  "confirmation number 0001",
  "the codes 1111 and 2222 are for you",
  "Login: ₱1234 charged. code 5555",
  "pincode 4444",
  "Use 1234 as your code",
  "Use 99887766 as the security code",
  "1234-5678 is your verification code",
  "🔐 Your code: 246810",
  "Your verification code is ２３４５６７",
  "Kode ſign in 123456",
  "Your code is 135790",
  "Your code is 12345 and your PIN 67890",
  "x".repeat(30) + " 4321 " + "y".repeat(40) + " code",
  "Code 1234 5678 9012",
  "otp 12 3456",
];
const unbound = bodies.map(body => ({body, code: unboundCode(body)}));
const now = 1700000000000;
const suggestionCases = [
  [{sender: "Bank", body: "Sign in\n@example.com #602913"}, "example.com", 1700000000, now, false],
  [{sender: "Bank", body: "Sign in\n@Example.COM #602913  \n\n"}, "EXAMPLE.com", 1699999900, now, false],
  [{sender: "Bank", body: "Sign in\r\n@other.com #602913"}, "example.com", 1700000000, now, true],
  [{sender: "Bank", body: "@example.com #12345678"}, "example.com", 1700000000, now, false],
  [{sender: "Bank", body: "@example.com #123456789"}, "example.com", 1700000000, now, false],
  [{sender: "Bank", body: "@example.com #123"}, "example.com", 1700000000, now, false],
  [{sender: "Bank", body: "@ex_ample.com #1234"}, "ex_ample.com", 1700000000, now, false],
  [{sender: "Bank", body: "Your code is 445566"}, "example.com", 1700000000, now, false],
  [{sender: "Bank", body: "Your code is 445566"}, "example.com", 1700000000, now, true],
  [{sender: "Bank", body: "Your code is 445566"}, "example.com", 1699999700, now, true],
  [{sender: "Bank", body: "Your code is 445566"}, "example.com", 1699999700.001, now, true],
  [{sender: "Bank", body: "Your code is 445566"}, "example.com", 1700000001, now, true],
  [{sender: "Bank", body: "Your code is 445566"}, "example.com", 1699999999.5, now, true],
  [{sender: "+1 (555) 010-0100", body: "code 1234"}, "", 1700000000, now, true],
  [{sender: "Bank<script>", body: "code 1234"}, "", 1700000000, now, true],
  [{sender: "x".repeat(33), body: "code 1234"}, "", 1700000000, now, true],
  [{sender: 42, body: "code 1234"}, "", 1700000000, now, true],
  [{body: "code 1234"}, "", 1700000000, now, true],
  [{sender: "Bank", body: 1234}, "", 1700000000, now, true],
  [{sender: "", body: "code 1234"}, "", 1700000000, now, true],
  [{sender: "Bank", body: "no digits here"}, "", 1700000000, now, true],
];
const suggestion = suggestionCases.map(([message, hostname, received, time, isUnbound]) => ({
  message, hostname, received, now: time, unbound: isUnbound,
  result: extractSuggestion(message, hostname, received, time, isUnbound),
}));

// pVault sealed message
const smsKey = "0123456789abcdef0123456789abcdef";
const smsAes = await crypto.subtle.importKey("raw", new TextEncoder().encode(smsKey), "AES-GCM", false, ["encrypt"]);
const smsIv = new Uint8Array(12).fill(7);
const smsClear = JSON.stringify({sender: "+15550100", body: "pSMS test one"});
const smsCipher = await crypto.subtle.encrypt({name: "AES-GCM", iv: smsIv}, smsAes, new TextEncoder().encode(smsClear));
const sms = {key: smsKey, body: b64([...smsIv, ...new Uint8Array(smsCipher)]), clear: smsClear};

// Vault
const rawKey = "0123456789abcdefghijklmnopqrstuv";
const subject = "user-123";
const vaultKey = await authVault.vaultKey(rawKey, subject);
const uriA = "otpauth://totp/Work?secret=JBSWY3DPEHPK3PXP&algorithm=SHA1&digits=6&period=30";
const uriB = "otpauth://totp/Home?secret=GEZDGNBVGY3TQOJQ&algorithm=SHA256&digits=8&period=60";
const id = n => "00000000-0000-4000-8000-" + String(n).padStart(12, "0");
const rowA = {id: id(1), uri: uriA, sites: ["https://example.com"]};
const rowB = {id: id(2), uri: uriB, sites: []};
const odd = {id: id(3), uri: "q\"\\\u0001\u001f\u007f é   😀 </script>", sites: ["https://a.com", "https://xn--bcher-kva.de"]};
const sealedItem = await authVault.seal(vaultKey, [rowA]);
const sealedPair = await authVault.seal(vaultKey, [rowA, rowB]);
const roundTrip = await authVault.unseal(vaultKey, sealedItem);
// Reference the derived key by sealing with WebCrypto directly so Rust can compare raw bytes.
const material = await crypto.subtle.importKey("raw", new TextEncoder().encode(rawKey), "HKDF", false, ["deriveBits", "deriveKey"]);
const derived = hex(await crypto.subtle.deriveBits({name: "HKDF", hash: "SHA-256", salt: new TextEncoder().encode(subject),
  info: new TextEncoder().encode("papamo/pautofill/authenticator-vault/v1")}, material, 256));
const edited = {...rowA, sites: ["https://example.com", "https://login.example.com"]};
const editedRemote = {...rowA, uri: uriA.replace("Work", "Work2")};
const rowC = {id: id(4), uri: uriB.replace("Home", "Other"), sites: []};
const scenarios = [
  {name: "first sync", local: [rowA, rowB], remote: [], base: {}},
  {name: "no change", local: [rowA, rowB], remote: [rowA, rowB], base: await authVault.hashes([rowA, rowB])},
  {name: "local edit", local: [edited, rowB], remote: [rowA, rowB], base: await authVault.hashes([rowA, rowB])},
  {name: "remote edit", local: [rowA, rowB], remote: [editedRemote, rowB], base: await authVault.hashes([rowA, rowB])},
  {name: "both edit", local: [edited, rowB], remote: [editedRemote, rowB], base: await authVault.hashes([rowA, rowB])},
  {name: "same edit", local: [edited, rowB], remote: [edited, rowB], base: await authVault.hashes([rowA, rowB])},
  {name: "local delete", local: [rowB], remote: [rowA, rowB], base: await authVault.hashes([rowA, rowB])},
  {name: "local delete remote edit", local: [rowB], remote: [editedRemote, rowB], base: await authVault.hashes([rowA, rowB])},
  {name: "remote delete", local: [rowA, rowB], remote: [rowB], base: await authVault.hashes([rowA, rowB])},
  {name: "remote delete local edit", local: [edited, rowB], remote: [rowB], base: await authVault.hashes([rowA, rowB])},
  {name: "additions both sides", local: [rowA, rowC], remote: [rowB, rowA], base: await authVault.hashes([rowA])},
  {name: "duplicate local ids", local: [rowA, edited], remote: [rowA], base: await authVault.hashes([rowA])},
];
const merge = [];
for (const scenario of scenarios) merge.push({...scenario, merged: await authVault.merge(scenario.local, scenario.remote, scenario.base)});
const unsealCases = [];
const sealRaw = async text => {
  const aes = await crypto.subtle.deriveKey({name: "HKDF", hash: "SHA-256", salt: new TextEncoder().encode(subject),
    info: new TextEncoder().encode("papamo/pautofill/authenticator-vault/v1")}, material, {name: "AES-GCM", length: 256}, false, ["encrypt"]);
  const ct = await crypto.subtle.encrypt({name: "AES-GCM", iv: fixedIv}, aes, new TextEncoder().encode(text));
  return b64([...fixedIv, ...new Uint8Array(ct)]);
};
for (const text of [
  JSON.stringify({version: 1, entries: [rowA]}),
  JSON.stringify({entries: [rowA], version: 1.0, extra: true}),
  "﻿" + JSON.stringify({version: 1, entries: []}),
  JSON.stringify({version: 2, entries: [rowA]}),
  JSON.stringify({version: 1, entries: {}}),
  JSON.stringify({version: 1, entries: [{...rowA, id: "ABC"}]}),
  JSON.stringify({version: 1, entries: [{...rowA, id: id(1).toUpperCase()}]}),
  JSON.stringify({version: 1, entries: [rowA, rowA]}),
  JSON.stringify({version: 1, entries: [{...rowA, uri: 5}]}),
  JSON.stringify({version: 1, entries: [{...rowA, sites: "https://example.com"}]}),
  JSON.stringify({version: 1, entries: [{...rowA, sites: ["example.com"]}]}),
  JSON.stringify({version: 1, entries: [{...rowA, sites: ["https://example.com/"]}]}),
  JSON.stringify({version: 1, entries: [{...rowA, sites: [5]}]}),
  JSON.stringify({version: 1, entries: [{id: id(5), uri: "anything", sites: []}]}),
  "not json",
]) {
  const payload = await sealRaw(text);
  try { unsealCases.push({payload, ok: await authVault.unseal(vaultKey, payload)}); }
  catch { unsealCases.push({payload, error: true}); }
}
const vault = {
  rawKey, subject, derived, iv: hex(fixedIv),
  sealedItem, sealedPair, roundTrip,
  hashes: {rows: [rowA, rowB, odd], values: await authVault.hashes([rowA, rowB, odd])},
  merge, unseal: unsealCases,
};

// Email envelope, built the way receiver/src/delivery.rs builds it.
const rsa = await crypto.subtle.generateKey({name: "RSA-OAEP", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: "SHA-256"}, true, ["wrapKey", "unwrapKey", "encrypt", "decrypt"]);
const pkcs8 = b64(await crypto.subtle.exportKey("pkcs8", rsa.privateKey));
const spki = b64(await crypto.subtle.exportKey("spki", rsa.publicKey));
const envelope = async event => {
  const key = crypto.getRandomValues(new Uint8Array(32));
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const wrapped = await crypto.subtle.encrypt({name: "RSA-OAEP"}, rsa.publicKey, key);
  const aes = await crypto.subtle.importKey("raw", key, "AES-GCM", false, ["encrypt"]);
  const cipher = await crypto.subtle.encrypt({name: "AES-GCM", iv}, aes, new TextEncoder().encode(JSON.stringify(event)));
  return JSON.stringify({key: b64(wrapped), iv: b64(iv), cipher: b64(cipher)});
};
const events = [
  {kind: "otp", value: "482913", sender: "alerts@bank.example", inbox: "me@work.example", expires: 1700000300000},
  {kind: "otp", value: "1234", expires: 1700000300000},
  {kind: "setup-code", value: "032105", sender: "autofill-test@papamo.dev", proof: "ab".repeat(24), expires: 1700000300000},
  {kind: "gmail-confirmation", value: "https://mail.google.com/mail/vf-abc123", expires: 1700000300000},
];
const lines = [];
for (const event of events) {
  const line = await envelope(event);
  lines.push({line, event: await decryptEmailEvent(line, rsa.privateKey)});
}
const email = {pkcs8, spki, lines};

// Phone health: the warning for a report of /otp/health, at a fixed time.
const healthNow = 1700000000, hour = 3600;
const healthReports = [
  {},
  {phones: [], recent_messages_7d: 0, missed_at: null},
  {phones: [{id: "a", last_message_at: healthNow - 60, checked_in_at: healthNow - hour}], recent_messages_7d: 30, missed_at: null},
  // A text reached the Mac after the phone's last one, or with no phone text at all.
  {phones: [{id: "a", last_message_at: healthNow - 5 * hour, checked_in_at: healthNow - hour}], recent_messages_7d: 30, missed_at: healthNow - hour},
  {phones: [{id: "a", last_message_at: null, checked_in_at: null}], recent_messages_7d: 0, missed_at: healthNow - hour},
  {phones: [], missed_at: healthNow - hour},
  // The phone has sent since, so the missed text is old news.
  {phones: [{id: "a", last_message_at: healthNow - 60, checked_in_at: null}], recent_messages_7d: 3, missed_at: healthNow - hour},
  {phones: [{id: "a", last_message_at: healthNow - hour, checked_in_at: null}], recent_messages_7d: 3, missed_at: healthNow - hour},
  // The daily check-in: late after 26 hours, and the most recent late one is named.
  {phones: [{id: "a", last_message_at: healthNow - 60, checked_in_at: healthNow - 26 * hour}], recent_messages_7d: 30, missed_at: null},
  {phones: [{id: "a", last_message_at: healthNow - 60, checked_in_at: healthNow - 26 * hour - 1}], recent_messages_7d: 30, missed_at: null},
  {phones: [{id: "a", last_message_at: null, checked_in_at: healthNow - 100 * hour - 1800}, {id: "b", last_message_at: null, checked_in_at: healthNow - 49 * hour}, {id: "c", last_message_at: null, checked_in_at: healthNow - hour}], recent_messages_7d: 0, missed_at: null},
  {phones: [{id: "a", last_message_at: null, checked_in_at: null}], recent_messages_7d: 0, missed_at: null},
  // Unusually quiet: 36 hours without a text from a phone that sent 14 or more in a week.
  {phones: [{id: "a", last_message_at: healthNow - 36 * hour - 1, checked_in_at: null}], recent_messages_7d: 14, missed_at: null},
  {phones: [{id: "a", last_message_at: healthNow - 36 * hour, checked_in_at: null}], recent_messages_7d: 14, missed_at: null},
  {phones: [{id: "a", last_message_at: healthNow - 80 * hour, checked_in_at: null}], recent_messages_7d: 13, missed_at: null},
  {phones: [{id: "a", last_message_at: healthNow - 80 * hour, checked_in_at: null}, {id: "b", last_message_at: healthNow - 50.5 * hour, checked_in_at: null}], recent_messages_7d: 40},
  // Anything but a number is no time at all.
  {phones: [{id: "a", last_message_at: "1", checked_in_at: "1"}, null, 5], recent_messages_7d: 40, missed_at: "1"},
  {phones: "none", recent_messages_7d: 40, missed_at: true},
];
const health = {now: healthNow, cases: healthReports.map(report => ({report, warning: phoneHealth.warning(report, healthNow)}))};

const fixture = {
  note: "Generated by generate.mjs from extension/*.js. Test keys only.",
  totp: {parse: totpParse, input: totpInput, origin},
  otp: {unbound, suggestion},
  sms, vault, email, health,
};
writeFileSync(new URL("fixture.json", import.meta.url), JSON.stringify(fixture, null, 1) + "\n");
console.log("wrote fixture.json");
