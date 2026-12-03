async function decryptEmailEvent(line,privateKey) {
  const unpack = value => Uint8Array.from(atob(value), c => c.charCodeAt(0));
  const packet = JSON.parse(line);
  const aes = await crypto.subtle.unwrapKey("raw", unpack(packet.key), privateKey, "RSA-OAEP", "AES-GCM", false, ["decrypt"]);
  const bytes = await crypto.subtle.decrypt({name:"AES-GCM",iv:unpack(packet.iv)},aes,unpack(packet.cipher));
  return JSON.parse(new TextDecoder().decode(bytes));
}
