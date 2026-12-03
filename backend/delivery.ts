type Event = {kind: "otp" | "gmail-confirmation" | "setup-code", value: string, proof?: string, sender?: string};
const encoder = new TextEncoder();
const b64 = (data: ArrayBuffer | Uint8Array) => Buffer.from(new Uint8Array(data)).toString("base64");

export function liveDelivery() {
  const listeners = new Map<string, Set<(event: Event) => Promise<void>>>();
  // Only an authenticated onboarding listener can open a temporary replay window.
  const pending = new Map<string, {event?: Event, expires: number, timer: ReturnType<typeof setTimeout>}>();
  function finish(address: string) {
    const setup = pending.get(address);
    if (setup) clearTimeout(setup.timer);
    pending.delete(address);
  }
  return {
    finish,
    close() { for (const address of pending.keys()) finish(address); },
    async listen(address: string, publicKey: unknown, signal: AbortSignal, onboarding = false) {
      let rsa: CryptoKey;
      try {
        if (typeof publicKey !== "string" || publicKey.length > 512) throw Error();
        rsa = await crypto.subtle.importKey("spki", Buffer.from(publicKey, "base64"),
          {name: "RSA-OAEP", hash: "SHA-256"}, false, ["wrapKey"]);
        if ((rsa.algorithm as RsaHashedKeyAlgorithm).modulusLength !== 2048) throw Error();
      } catch { return new Response(null, {status: 400}); }
      const group = listeners.get(address) ?? new Set();
      if (group.size >= 4) return new Response(null, {status: 429});
      let close = () => {};
      const stream = new ReadableStream({
        start(controller) {
          let closed = false;
          const send = async (event: Event, expires = Date.now() + 300000) => {
            const aes = await crypto.subtle.generateKey({name:"AES-GCM",length:256}, true, ["encrypt"]);
            const iv = crypto.getRandomValues(new Uint8Array(12));
            const payload = encoder.encode(JSON.stringify({...event, expires}));
            const cipher = await crypto.subtle.encrypt({name:"AES-GCM",iv}, aes, payload);
            const key = await crypto.subtle.wrapKey("raw", aes, rsa, "RSA-OAEP");
            if (!closed && controller.desiredSize! > 0)
              controller.enqueue(encoder.encode(JSON.stringify({key:b64(key),iv:b64(iv),cipher:b64(cipher)})+"\n"));
          };
          const pulse = setInterval(() => {
            if (controller.desiredSize! <= 0) return close();
            controller.enqueue(encoder.encode("\n"));
          }, 12000);
          close = () => {
            if (closed) return;
            closed = true;
            clearInterval(pulse);
            signal.removeEventListener("abort",close);
            group.delete(send);
            if (!group.size && listeners.get(address) === group) listeners.delete(address);
            controller.close();
          };
          group.add(send);
          listeners.set(address,group);
          controller.enqueue(encoder.encode("\n"));
          signal.addEventListener("abort",close,{once:true});
          if (signal.aborted) return close();
          if (onboarding) {
            let setup = pending.get(address);
            if (setup && setup.expires <= Date.now()) { finish(address); setup = undefined; }
            if (!setup) {
              const ttl = 15 * 60 * 1000;
              setup = {expires: Date.now() + ttl, timer: setTimeout(() => finish(address), ttl)};
              pending.set(address, setup);
            }
            if (setup.event) void send(setup.event, Math.min(setup.expires, Date.now()+300000)).catch(close);
          }
        },
        cancel() { close(); }
      });
      return new Response(stream,{headers:{"Content-Type":"application/x-ndjson","Cache-Control":"no-store, no-transform","X-Accel-Buffering":"no"}});
    },
    async deliver(address: string, event: Event) {
      const setup = pending.get(address);
      if (event.kind === "gmail-confirmation" && setup && setup.expires > Date.now()) setup.event = event;
      await Promise.all(Array.from(listeners.get(address) ?? [], send => send(event)));
    }
  };
}
