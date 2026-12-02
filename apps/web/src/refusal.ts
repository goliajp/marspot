// what the status says when a connection or a pasted pairing string did not
// get this device in.  A studio that refuses a pairing says why: the relay
// ends the call with `studio refused: <code>`.  A studio that only closes
// (a direct connection, an older relay) leaves the reason open.  The relay's
// texts name the role "studio"; they are parsed on the way and stay as they
// are on the wire, and the page says "your Mac" when it shows them

const REFUSED = "studio refused: ";
const OFFLINE = "studio offline";
export const CLOSED = "your Mac closed the connection";

const REASONS: Record<string, string> = {
  "pairing-closed": "the string has expired, has paired a device already, or a newer one replaced it: make a new one on your Mac",
  "pairing-proof": "the string is not your Mac's open pairing: make a new one on your Mac",
  "device-other-key": "your Mac knows this device by another key: remove this device on your Mac, then pair with a new string",
  "devices-full": "your Mac's device table is full: remove a device on your Mac, then pair with a new string",
};

// relay texts of this and older relays, as the page shows them
const RELAY: Record<string, string> = {
  "the studio did not answer": "your Mac did not answer",
  "the studio left": "your Mac left",
  "the relay holds as many studios as it may": "the relay holds as many Macs as it may",
};

// a connection's end as a person reads it
export function readable(message: string): string {
  if (message.startsWith(REFUSED)) {
    const code = message.slice(REFUSED.length);
    return `your Mac refused: ${REASONS[code] ?? code}`;
  }
  if (message.startsWith(OFFLINE)) {
    const seen = /; last seen (\d+)$/.exec(message);
    return seen ? `your Mac is offline (last seen ${new Date(Number(seen[1]) * 1000).toLocaleString()})` : "your Mac is offline";
  }
  return RELAY[message] ?? message;
}

// `kept`: the page keeps a Mac it paired with before, which an empty
// field reaches
export function pairingFailed(message: string, kept: boolean): string {
  const tail = kept ? ". Leave the field empty to reach the paired Mac" : "";
  if (message.startsWith(REFUSED)) {
    const code = message.slice(REFUSED.length);
    return `Your Mac refused this pairing string: ${REASONS[code] ?? code}${tail}`;
  }
  if (message === CLOSED) {
    return `Your Mac refused this pairing string: it has expired or was used, or your Mac knows this device by another key${tail}`;
  }
  return `Could not pair: ${readable(message)}${tail}`;
}
