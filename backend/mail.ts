import { testSubject } from "./setup-verification";
import PostalMime from "postal-mime";
import { SMTPServer } from "smtp-server";
import type { openRegistry } from "./registry";

const limit = 512 * 1024;
const smtpError = (responseCode: number, message: string) => Object.assign(new Error(message), {responseCode});

export async function readEvent(raw: Buffer) {
  const mail = await PostalMime.parse(raw, {maxNestingDepth: 12, maxHeadersSize: 32768, maxPartCount: 80});
  const text = [mail.subject, mail.text, mail.html?.replace(/<[^>]*>/g, " ")].filter(Boolean).join(" ");
  if (mail.from?.address?.toLowerCase() === "forwarding-noreply@google.com") {
    const links = (mail.text ?? "").concat(" ", mail.html ?? "").match(/https:\/\/[^\s<>"']+/gi) ?? [];
    for (const rawLink of links) {
      try {
        const url = new URL(rawLink.replaceAll("&amp;", "&"));
        if (["mail-settings.google.com","mail.google.com"].includes(url.hostname) &&
            !url.username && !url.password && !url.port && /^\/mail\/vf-(?:[A-Za-z0-9_=-]+|(?:%5B|\[)[A-Za-z0-9_=-]+(?:%5D|\])-[A-Za-z0-9_=-]+)$/.test(url.pathname) &&
            !url.search && !url.hash)
          return {kind:"gmail-confirmation" as const, value:url.href};
      } catch { /* Ignore malformed links. */ }
    }
    return;
  }
  const sender = mail.from?.address?.toLowerCase();
  const originalSubject = mail.subject?.replace(/^(?:(?:fw|fwd):\s*)+/i, "").trim();
  if (originalSubject === testSubject && sender) {
    const match = /Your pAutofill setup code is (\d{6})\b/.exec(text);
    if (match) return {kind:"setup-code" as const,value:match[1],sender};
    return;
  }
  const codes = new Set<string>();
  const keyword = "(?:verification code|security code|one[- ]time (?:code|password)|login code|sign[- ]in code|passcode|OTP|code)";
  for (const pattern of [
    new RegExp("\\b"+keyword+"(?:\\s+is)?[\\s:#-]{1,20}(\\d{4,8})\\b","gi"),
    new RegExp("\\b(\\d{4,8})\\s+is\\s+your\\s+"+keyword+"\\b","gi")
  ]) for (const match of text.matchAll(pattern)) codes.add(match[1]);
  if (codes.size === 1) {
    const address = mail.from?.address;
    const sender = address && address.length <= 254 && /^[^\s<>@]+@[^\s<>@]+$/.test(address) ? address : undefined;
    return {kind:"otp" as const,value:[...codes][0],sender};
  }
}

export function mailReceiver(registry: ReturnType<typeof openRegistry>, tls?: {key: Buffer, cert: Buffer}) {
  return new SMTPServer({
    ...tls, disabledCommands: tls ? ["AUTH"] : ["AUTH","STARTTLS"], authOptional:true,
    size:limit, maxClients:32, socketTimeout:30000, disableReverseLookup:true, logger:false,
    onRcptTo(rcpt, session, done) {
      if (tls && !session.secure) return done(smtpError(530,"STARTTLS required"));
      if (session.envelope.rcptTo.length) return done(smtpError(452,"One recipient per transaction"));
      done(registry.hasAlias(rcpt.address.toLowerCase()) ? undefined : smtpError(550,"Unknown recipient"));
    },
    onData(stream, session, done) {
      const receive = async () => {
        let size = 0;
        const chunks: Buffer[] = [];
        for await (const chunk of stream) {
          size += chunk.length;
          if (size <= limit) chunks.push(Buffer.from(chunk));
        }
        if (size > limit || stream.sizeExceeded) throw smtpError(552,"Message too large");
        const event = await readEvent(Buffer.concat(chunks));
        if (event) await registry.deliver(session.envelope.rcptTo[0].address.toLowerCase(), event);
      };
      receive().then(()=>done(), error=>done(error.responseCode === 552 ? error : smtpError(554,"Unable to process message")));
    }
  });
}
