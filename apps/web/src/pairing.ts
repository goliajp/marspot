// the pairing string the studio prints (`marspot-remote pair`): `mp1.` and
// base64url of
//   0x01 | route id (16) | studio identity key (32) | pairing key (32)
//   | expires u64 BE | web key fingerprint len u8 | fingerprint
//   | relay address len u8 | relay address (host:port)

// what a paired device keeps to reach its studio again: never the pairing key
export type Studio = {
  relay: string;
  route: Uint8Array<ArrayBuffer>;
  identity: Uint8Array<ArrayBuffer>;
};

export type Pairing = Studio & {
  key: Uint8Array<ArrayBuffer>;
  // unix seconds
  expires: number;
};

const ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

function unb64url(s: string): Uint8Array<ArrayBuffer> | null {
  if (s.length % 4 === 1) return null;
  const out: number[] = [];
  let acc = 0;
  let bits = 0;
  for (const c of s) {
    const v = ALPHABET.indexOf(c);
    if (v < 0) return null;
    acc = ((acc << 6) | v) & 0xffffff;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out.push((acc >> bits) & 0xff);
    }
  }
  return Uint8Array.from(out);
}

// a relay address: a name or an IPv4 address, or [IPv6], and a port
const ADDRESS = /^([A-Za-z0-9.-]+|\[[0-9A-Fa-f:.]+\]):(\d{1,5})$/;

export function parsePairing(text: string): Pairing | null {
  const s = text.trim();
  if (!s.startsWith("mp1.")) return null;
  const b = unb64url(s.slice(4));
  if (!b || b[0] !== 1) return null;
  let at = 1;
  const take = (n: number): Uint8Array<ArrayBuffer> | null => {
    if (at + n > b.length) return null;
    at += n;
    return b.slice(at - n, at);
  };
  const route = take(16);
  const identity = take(32);
  const key = take(32);
  const exp = take(8);
  const web = take(1);
  if (!route || !identity || !key || !exp || !web || !take(web[0])) return null;
  const n = take(1);
  const relayBytes = n && take(n[0]);
  if (!relayBytes || at !== b.length) return null;
  const relay = new TextDecoder("utf-8", { fatal: false }).decode(relayBytes);
  const port = ADDRESS.exec(relay)?.[2];
  if (!port || Number(port) < 1 || Number(port) > 65535) return null;
  const expires = Number(new DataView(exp.buffer).getBigUint64(0));
  return { relay, route, identity, key, expires };
}

// where the page reaches the relay, and the one origin its connections may go to
export function relayOrigin(p: Studio): string {
  return `https://${p.relay}`;
}

// why the page cannot use this pairing string's relay, if it cannot: a
// content security policy's host-source has no form for an IPv6 literal, so
// the page could not restrict its connections to that relay alone
export function relayProblem(p: Studio): string | null {
  if (p.relay.startsWith("[")) {
    return "This pairing string names its relay by an IPv6 address, which the page cannot limit its connections to: run the relay under a name or an IPv4 address";
  }
  return null;
}
