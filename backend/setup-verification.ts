import { createHash, randomBytes, randomInt } from "node:crypto";

export const testSender = "autofill-test@papamo.dev";
export const testSubject = "Your pAutofill setup code";
const hash = (value: string) => createHash("sha256").update(value).digest("hex");
const minute = 60_000;

export function setupVerification(key: string, send = fetch, now = Date.now) {
  const pending = new Map<string, {recipient: string, digest: string, proof: string, expires: number}>();
  const cooldown = new Map<string, number>();
  let sends: number[] = [];
  function prune() {
    for (const [id, item] of pending) if (item.expires <= now()) pending.delete(id);
    for (const [id, until] of cooldown) if (until <= now()) cooldown.delete(id);
    sends = sends.filter(time => time > now() - 60 * minute);
  }
  return {
    async start(alias: string, recipient: unknown) {
      if (!key) return 503;
      if (typeof recipient !== "string" || recipient.length > 254 ||
          !/^[A-Z0-9._%+~-]+@[A-Z0-9-]+(?:\.[A-Z0-9-]+)+$/i.test(recipient) ||
          recipient.toLowerCase().endsWith("@"+alias.split("@")[1])) return 400;
      prune();
      const target = hash(recipient.toLowerCase());
      if (cooldown.has(alias) || cooldown.has(target) || sends.length >= 100) return 429;
      cooldown.set(alias, now()+minute);
      cooldown.set(target, now()+minute);
      sends.push(now());
      const code = randomInt(1_000_000).toString().padStart(6,"0");
      const challenge = {recipient:recipient.toLowerCase(), digest:hash(alias+code), proof:randomBytes(24).toString("hex"), expires:now()+5*minute};
      pending.set(alias,challenge);
      try {
        const response = await send("https://api.resend.com/emails", {
          method:"POST", headers:{Authorization:"Bearer "+key,"Content-Type":"application/json"},
          body:JSON.stringify({from:"pAutofill <"+testSender+">",to:[recipient],subject:testSubject,
            text:"Your pAutofill setup code is "+code+". It expires in five minutes."}),
          signal:AbortSignal.timeout(10000)
        });
        if (response.ok) return 202;
      } catch { /* Keep provider details and recipients out of logs. */ }
      if (pending.get(alias) === challenge) pending.delete(alias);
      return 503;
    },
    returned(alias: string, code: string, sender: string | undefined) {
      const item = pending.get(alias);
      if (!item || item.expires <= now()) return;
      if (sender !== testSender && sender !== item.recipient) return;
      if (item.digest === hash(alias+code)) return item.proof;
    },
    complete(alias: string, proof: unknown) {
      const item = pending.get(alias);
      if (!item || item.expires <= now() || proof !== item.proof) return false;
      pending.delete(alias);
      // A verified inbox can be followed immediately by a different inbox.
      // Its recipient cooldown still applies across aliases.
      cooldown.delete(alias);
      return item.recipient;
    }
  };
}
