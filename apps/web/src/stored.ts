// the studio this device has paired with, kept in localStorage: its relay,
// route and identity key.  The pairing key is never kept: it enrols a device,
// and anyone who read it while it is valid could enrol another

import { hex } from "./device.js";
import type { Studio } from "./pairing.js";
import { parsePairing } from "./pairing.js";

const STUDIO_KEY = "marspot.studio";
// what older builds kept: the whole pairing string, and the paired identity
const OLD_PAIRING_KEY = "marspot.pairing";
const OLD_PAIRED_KEY = "marspot.paired";

function unhex(s: unknown, n: number): Uint8Array<ArrayBuffer> | null {
  if (typeof s !== "string" || s.length !== 2 * n || !/^[0-9a-f]*$/.test(s)) return null;
  return Uint8Array.from(s.match(/../g) ?? [], (x) => parseInt(x, 16));
}

export function saveStudio(s: Studio): void {
  localStorage.setItem(STUDIO_KEY, JSON.stringify({ relay: s.relay, route: hex(s.route), identity: hex(s.identity) }));
}

function read(): Studio | null {
  const text = localStorage.getItem(STUDIO_KEY);
  if (text === null) return null;
  let v: { relay?: unknown; route?: unknown; identity?: unknown };
  try {
    v = JSON.parse(text);
  } catch {
    return null;
  }
  const route = unhex(v.route, 16);
  const identity = unhex(v.identity, 32);
  if (typeof v.relay !== "string" || !route || !identity) return null;
  return { relay: v.relay, route, identity };
}

// the paired studio.  What an older build kept is dropped, after turning a
// pairing string it had paired with into the record
export function loadStudio(): Studio | null {
  const old = localStorage.getItem(OLD_PAIRING_KEY);
  const paired = localStorage.getItem(OLD_PAIRED_KEY);
  localStorage.removeItem(OLD_PAIRING_KEY);
  localStorage.removeItem(OLD_PAIRED_KEY);
  const p = old === null ? null : parsePairing(old);
  if (p && paired === hex(p.identity) && read() === null) saveStudio(p);
  return read();
}
