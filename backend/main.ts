import { readFileSync } from "node:fs";
import { mailReceiver } from "./mail";
import { openRegistry } from "./registry";

const command = process.argv[2] ?? "serve";
if (!["serve", "issue-token"].includes(command)) throw new Error("Use serve or issue-token");
const exchangeKey = process.env.PAUTOFILL_ACCOUNT_KEY ? readFileSync(process.env.PAUTOFILL_ACCOUNT_KEY,"utf8").trim() : "";
const registry = openRegistry(process.env.PAUTOFILL_DB ?? "pautofill.sqlite", process.env.PAUTOFILL_MAIL_DOMAIN ?? "", process.env.PAUTOFILL_BROWSER_ENROLLMENT === "1",exchangeKey);
if (command === "issue-token") {
  process.stdout.write(registry.issue() + "\n");
  registry.close();
} else {
  const host = process.env.SMTP_HOST ?? "127.0.0.1";
  const { SMTP_KEY, SMTP_CERT } = process.env;
  if (!!SMTP_KEY !== !!SMTP_CERT || (host !== "127.0.0.1" && !SMTP_KEY))
    throw new Error("Public SMTP requires SMTP_KEY and SMTP_CERT for STARTTLS.");
  const smtp = mailReceiver(registry, SMTP_KEY && SMTP_CERT ? {key:readFileSync(SMTP_KEY),cert:readFileSync(SMTP_CERT)} : undefined);
  smtp.on("error", (error: NodeJS.ErrnoException) => {
    // The SMTP library also emits per-connection failures on the server.
    // Preserve the listener on disconnects and never log error text from a message.
    if (error.syscall === "listen" || error.code === "EADDRINUSE" || error.code === "EACCES") {
      console.error("SMTP listener failed to bind");
      process.exit(1);
    }
  });
  smtp.listen(Number(process.env.SMTP_PORT ?? 2525),host);
  const server = Bun.serve({
    idleTimeout: 60,
    hostname: "127.0.0.1",
    port: Number(process.env.PORT ?? 47833),
    maxRequestBodySize: 16 * 1024 * 1024,
    fetch: registry.fetch,
    error: () => new Response(null, { status: 500 }),
  });
  console.info("pAutofill alias API listening on", server.url.origin);
}
