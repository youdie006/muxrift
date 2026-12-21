import "./test-env.mjs";
// Run with `node --test npm/**/*.test.mjs`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { publishSummary, wantedSpecs } from "./summary.js";

test("a clean run says so and is ok", () => {
  const s = publishSummary("0.1.0", 3, []);
  assert.equal(s.ok, true);
  assert.match(s.text, /all resolvable/);
});

test("a run with an unresolvable package must not claim it is resolvable", () => {
  // The old summary printed "(resolvable)" unconditionally, so a release
  // missing one platform package reported success - and the install that
  // followed removed the working platform package and put nothing back.
  const s = publishSummary("0.1.0", 3, ["@youdie006/muxrift-linux-x64@0.1.0"]);
  assert.equal(s.ok, false, "the run failed and must say so");
  assert.doesNotMatch(s.text, /all resolvable/);
  assert.match(s.text, /NOT resolvable/);
  assert.match(s.text, /muxrift-linux-x64@0\.1\.0/, "names the package");
});

test("it names every unresolvable package, not just the first", () => {
  const s = publishSummary("1.0.0", 3, ["a@1.0.0", "b@1.0.0"]);
  assert.match(s.text, /a@1\.0\.0/);
  assert.match(s.text, /b@1\.0\.0/);
});

test("every spec the check asks about carries the scope", () => {
  // An unscoped name is not a package that exists; the check would only time out.
  const platforms = [{ pkg: "muxrift-linux-x64" }, { pkg: "muxrift-darwin-arm64" }];
  const specs = wantedSpecs("@youdie006", platforms, "1.2.3");
  assert.deepEqual(specs, [
    "@youdie006/muxrift@1.2.3",
    "@youdie006/muxrift-linux-x64@1.2.3",
    "@youdie006/muxrift-darwin-arm64@1.2.3",
  ]);
  for (const s of specs) {
    assert.ok(s.startsWith("@youdie006/"), `unscoped spec would never resolve: ${s}`);
  }
});
