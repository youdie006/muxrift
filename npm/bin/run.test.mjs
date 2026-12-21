import "../test-env.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const runJs = fileURLToPath(new URL("./run.js", import.meta.url));
test("a signal to the launcher reaches the binary", { timeout: 10_000 }, async (t) => {
  // Wait for readiness from the child itself, without requiring pgrep.
  const readyFile = join(process.env.HOME, "child-ready");
  const childSource = `require("node:fs").writeFileSync(${JSON.stringify(readyFile)}, String(process.pid)); setInterval(() => {}, 1000); setTimeout(() => process.exit(99), 5000)`;
  const launcher = spawn(process.execPath, ["-e",
    `require(${JSON.stringify(runJs)}).run(${JSON.stringify(process.execPath)}, ["-e", ${JSON.stringify(childSource)}])`,
  ], { stdio: "ignore" });
  let child;
  t.after(() => {
    if (launcher.exitCode === null) launcher.kill("SIGKILL");
    if (child) { try { process.kill(child, "SIGKILL"); } catch {} }
  });
  for (let i = 0; i < 100 && !existsSync(readyFile); i++) {
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  assert.ok(existsSync(readyFile), "child became ready");
  child = Number(readFileSync(readyFile, "utf8"));
  assert.ok(Number.isInteger(child) && child > 0);
  const ended = once(launcher, "exit");
  launcher.kill("SIGTERM");
  const [code, signal] = await ended;
  assert.equal(signal, null, "launcher waited for its child");
  assert.equal(code, 143, "128 + SIGTERM");
  assert.throws(() => process.kill(child, 0), "child did not outlive its launcher");
  child = null;
});
test("the binary's own exit status passes through", async () => {
  const launcher = spawn(process.execPath, ["-e",
    `require(${JSON.stringify(runJs)}).run("sh", ["-c", "exit 3"])`,
  ], { stdio: "ignore" });
  const [code] = await once(launcher, "exit");
  assert.equal(code, 3);
});
