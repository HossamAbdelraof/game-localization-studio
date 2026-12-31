import assert from "node:assert/strict";
import test from "node:test";
import { isAuthorizedToken } from "../lib/auth";

test("constant-time Bearer token authorization handles valid and invalid inputs", () => {
  assert.equal(isAuthorizedToken("Bearer super-secret", "super-secret"), true);
  assert.equal(isAuthorizedToken("Bearer   super-secret  ", " super-secret "), true);
  assert.equal(isAuthorizedToken("Bearer wrong", "super-secret"), false);
  assert.equal(isAuthorizedToken("Bearer super-secre", "super-secret"), false);
  assert.equal(isAuthorizedToken("Basic super-secret", "super-secret"), false);
  assert.equal(isAuthorizedToken("Bearer ", "super-secret"), false);
  assert.equal(isAuthorizedToken("", "super-secret"), false);
  assert.equal(isAuthorizedToken(null, "super-secret"), false);
  assert.equal(isAuthorizedToken("Bearer secret", null), false);
  assert.equal(isAuthorizedToken("Bearer secret", "   "), false);
});
