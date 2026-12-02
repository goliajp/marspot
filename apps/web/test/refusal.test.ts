// what the page says when a pairing does not get in: `bun test` in apps/web

import { expect, test } from "bun:test";

import { pairingFailed } from "../src/refusal.ts";

test("a refusal the studio gave a reason for names it", () => {
  expect(pairingFailed("studio refused: device-other-key", false)).toBe(
    "The studio refused this pairing string: the studio knows this device by another key: remove this device on the studio, then pair with a new string",
  );
  expect(pairingFailed("studio refused: pairing-closed", false)).toContain("has expired");
  expect(pairingFailed("studio refused: something newer", false)).toBe("The studio refused this pairing string: something newer");
});

test("a kept studio is offered whatever went wrong", () => {
  const hint = ". Leave the field empty to reach the paired studio";
  expect(pairingFailed("studio refused: pairing-proof", true).endsWith(hint)).toBe(true);
  expect(pairingFailed("the studio closed the connection", true).endsWith(hint)).toBe(true);
  expect(pairingFailed("could not reach the relay at r:1 (x)", true)).toBe(`Could not pair: could not reach the relay at r:1 (x)${hint}`);
  expect(pairingFailed("the studio closed the connection", false)).not.toContain("Leave the field empty");
});

test("a studio that only closed is taken as a refusal with every reason it may have", () => {
  const t = pairingFailed("the studio closed the connection", false);
  expect(t).toContain("expired");
  expect(t).toContain("another key");
});
