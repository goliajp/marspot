// the pairing string as the studio encodes it: `bun test` in apps/web

import { expect, test } from "bun:test";

import { parsePairing, relayOrigin, relayProblem } from "../src/pairing.ts";

// the studio side's test encodes the same fields to the same string
const FIXED = "mp1.AQEBAQEBAQEBAQEBAQEBAQECAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAAAAAHE_swAAEnJlbGF5LmV4YW1wbGU6NDQzMw";

test("a pairing string the studio made reads back field for field", () => {
  const p = parsePairing(`  ${FIXED}\n`);
  expect(p).not.toBeNull();
  if (!p) return;
  expect([...p.route]).toEqual(Array(16).fill(1));
  expect([...p.identity]).toEqual(Array(32).fill(2));
  expect([...p.key]).toEqual(Array(32).fill(3));
  expect(p.expires).toBe(1_900_000_000);
  expect(p.relay).toBe("relay.example:4433");
  expect(relayOrigin(p)).toBe("https://relay.example:4433");
});

test("damaged strings are refused", () => {
  expect(parsePairing(FIXED.slice(0, -1))).toBeNull();
  expect(parsePairing(FIXED.replace("mp1.", "mp2."))).toBeNull();
  expect(parsePairing(`${FIXED}AAAA`)).toBeNull();
  expect(parsePairing("mp1.!!!!")).toBeNull();
  expect(parsePairing("marspot1:00@127.0.0.1:1")).toBeNull();
});

test("a relay named by an IPv6 address is refused with the reason, others are taken", () => {
  const p = parsePairing(FIXED);
  expect(p).not.toBeNull();
  if (!p) return;
  expect(relayProblem(p)).toBeNull();
  expect(relayProblem({ ...p, relay: "127.0.0.1:4433" })).toBeNull();
  expect(relayProblem({ ...p, relay: "[::1]:4433" })).toContain("IPv6");
});
