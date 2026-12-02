// what the page says when a pairing does not get in: `bun test` in apps/web

import { expect, test } from "bun:test";

import { CLOSED, pairingFailed, readable } from "../src/refusal.ts";

test("a refusal the Mac gave a reason for names it", () => {
  expect(pairingFailed("studio refused: device-other-key", false)).toBe(
    "Your Mac refused this pairing string: your Mac knows this device by another key: remove this device on your Mac, then pair with a new string",
  );
  expect(pairingFailed("studio refused: pairing-closed", false)).toContain("has expired");
  expect(pairingFailed("studio refused: something newer", false)).toBe("Your Mac refused this pairing string: something newer");
});

test("a kept Mac is offered whatever went wrong", () => {
  const hint = ". Leave the field empty to reach the paired Mac";
  expect(pairingFailed("studio refused: pairing-proof", true).endsWith(hint)).toBe(true);
  expect(pairingFailed(CLOSED, true).endsWith(hint)).toBe(true);
  expect(pairingFailed("could not reach the relay at r:1 (x)", true)).toBe(`Could not pair: could not reach the relay at r:1 (x)${hint}`);
  expect(pairingFailed(CLOSED, false)).not.toContain("Leave the field empty");
});

test("a Mac that only closed is taken as a refusal with every reason it may have", () => {
  const t = pairingFailed(CLOSED, false);
  expect(t).toContain("expired");
  expect(t).toContain("another key");
});

test("what a relay of this or an older build says reads as your Mac", () => {
  expect(readable("studio offline")).toBe("your Mac is offline");
  expect(readable("studio offline; last seen 1700000000")).toStartWith("your Mac is offline (last seen ");
  expect(readable("the studio did not answer")).toBe("your Mac did not answer");
  expect(readable("your Mac did not answer")).toBe("your Mac did not answer");
  expect(readable("the studio left")).toBe("your Mac left");
  expect(readable("the relay holds as many studios as it may")).toBe("the relay holds as many Macs as it may");
  expect(readable("studio refused: devices-full")).toStartWith("your Mac refused: your Mac's device table is full");
  expect(pairingFailed("studio offline", false)).toBe("Could not pair: your Mac is offline");
  for (const m of ["studio offline", "studio offline; last seen 1700000000", "the studio left", "studio refused: pairing-proof", CLOSED]) {
    expect(readable(m)).not.toContain("studio");
    expect(pairingFailed(m, true)).not.toContain("studio");
  }
});
