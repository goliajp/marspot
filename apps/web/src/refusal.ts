// what the status says when a pasted pairing string did not get this device
// in.  A studio that refuses a pairing says why: the relay ends the call
// with `studio refused: <code>`.  A studio that only closes (a direct
// connection, an older relay) leaves the reason open

const REFUSED = "studio refused: ";

const REASONS: Record<string, string> = {
  "pairing-closed": "the string has expired, has paired a device already, or a newer one replaced it: make a new one on the studio",
  "pairing-proof": "the string is not the studio's open pairing: make a new one on the studio",
  "device-other-key": "the studio knows this device by another key: remove this device on the studio, then pair with a new string",
  "devices-full": "the studio's device table is full: remove a device on the studio, then pair with a new string",
};

// `kept`: the page keeps a studio it paired with before, which an empty
// field reaches
export function pairingFailed(message: string, kept: boolean): string {
  const tail = kept ? ". Leave the field empty to reach the paired studio" : "";
  if (message.startsWith(REFUSED)) {
    const code = message.slice(REFUSED.length);
    return `The studio refused this pairing string: ${REASONS[code] ?? code}${tail}`;
  }
  if (message === "the studio closed the connection") {
    return `The studio refused this pairing string: it has expired or was used, or the studio knows this device by another key${tail}`;
  }
  return `Could not pair: ${message}${tail}`;
}
