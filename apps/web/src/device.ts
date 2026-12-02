// this browser's device: an id and a P-256 key made by WebCrypto that
// cannot be exported, kept in IndexedDB; the studio records its public half

export type Device = {
  id: Uint8Array<ArrayBuffer>;
  publicKey: Uint8Array<ArrayBuffer>;
  key: CryptoKey;
};

const DB = "marspot";
const STORE = "device";

function request<T>(r: IDBRequest<T>): Promise<T> {
  return new Promise((ok, fail) => {
    r.onsuccess = () => ok(r.result);
    r.onerror = () => fail(r.error);
  });
}

async function store(): Promise<IDBDatabase> {
  const open = indexedDB.open(DB, 1);
  open.onupgradeneeded = () => open.result.createObjectStore(STORE);
  return request(open);
}

export function hex(b: Uint8Array<ArrayBuffer>): string {
  return Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
}

export function unhex(s: string): Uint8Array<ArrayBuffer> | null {
  if (!/^([0-9a-f]{2})*$/i.test(s)) return null;
  return Uint8Array.from(s.match(/../g) ?? [], (x) => parseInt(x, 16));
}

// the device, made the first time
export async function device(): Promise<Device> {
  const db = await store();
  const kept = (await request(db.transaction(STORE).objectStore(STORE).get("self"))) as Device | undefined;
  if (kept) return kept;
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, ["sign"]);
  const made: Device = {
    id: crypto.getRandomValues(new Uint8Array(16)),
    publicKey: new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey)),
    key: pair.privateKey,
  };
  await request(db.transaction(STORE, "readwrite").objectStore(STORE).put(made, "self"));
  return made;
}

// the line the studio's device table takes for this browser
export function deviceLine(d: Device): string {
  return `${hex(d.id)}\t${hex(d.publicKey)}\tsig\tweb`;
}

// ECDSA P-256 over SHA-256 of the challenge, as `r || s`
export async function sign(d: Device, challenge: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>> {
  return new Uint8Array(await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, d.key, challenge));
}
