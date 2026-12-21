import "./test-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { repo, run } from "./fixtures.mjs";

const workflow = readFileSync(join(repo, ".github/workflows/release.yml"), "utf8");
// These checks intentionally inspect the actual workflow without a YAML dependency.
const jobs = Object.fromEntries([...workflow.matchAll(/^  ([a-z-]+):\n([\s\S]*?)(?=^  [a-z-]+:|$(?![\s\S]))/gm)]
  .map(([, name, body]) => [name, body]));
function notesScript() {
  const job = Object.values(jobs).find((body) => body.includes("' CHANGELOG.md > RELEASE_NOTES.md"));
  assert.ok(job, "a workflow job extracts release notes from CHANGELOG.md");
  const script = job.match(/        run: \|\n((?:          .*\n|\n)+)/)?.[1];
  assert.ok(script, "the notes shell script is available");
  return script.replace(/^          /gm, "");
}
function extract(changelog) {
  const dir = join(process.env.HOME, "notes");
  mkdirSync(dir);
  writeFileSync(join(dir, "CHANGELOG.md"), changelog);
  return { dir, result: run("bash", ["-c", notesScript()], {
    cwd: dir, env: { ...process.env, GITHUB_REF_NAME: "v0.1.0" },
  }) };
}

test("release notes are validated before every build and reused by the release", () => {
  assert.ok(jobs.notes, "a first job validates the notes");
  assert.match(jobs.build, /^    needs: notes$/m);
  assert.doesNotMatch(jobs.notes, /^    if:/m, "PR and manual builds must not be skipped");
  assert.match(jobs.notes, /if: startsWith\(github.ref, 'refs\/tags\/v'\)/);
  assert.match(jobs.notes, /uses: actions\/upload-artifact@[^\n]+\n        if: startsWith\(github.ref, 'refs\/tags\/v'\)\n        with:\n          name: release-notes\n          path: RELEASE_NOTES.md/);
  assert.match(jobs.release, /^    needs: build$/m);
  assert.match(jobs.release, /uses: actions\/download-artifact@[^\n]+\n        with:\n          name: release-notes/);
  assert.match(jobs.release, /body_path: RELEASE_NOTES.md/);
  assert.doesNotMatch(jobs.release, /CHANGELOG.md/, "the release consumes the already validated notes");
});
for (const heading of ["## 0.1.0 - 2026-12-21", "## [0.1.0] - 2026-12-21"]) {
  test(`release notes extract only ${heading}`, () => {
    const { dir, result } = extract(`# Changelog\n\n## Unreleased\n\n- Later.\n\n${heading}\n\n- Shipped.\n### Details\n- More.\n\n## 0.0.9\n\n- Older.\n`);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(readFileSync(join(dir, "RELEASE_NOTES.md"), "utf8"), "- Shipped.\n### Details\n- More.\n");
  });
}
for (const changelog of ["## Unreleased\n\n- Pending.\n", "## 0.1.0\n\n## 0.0.9\n- Older.\n"]) {
  test("missing or empty versioned notes explain how to rename Unreleased and re-tag", () => {
    const { result } = extract(changelog);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /CHANGELOG.md has no notes for v0.1.0/);
    assert.match(result.stderr, /[Rr]ename "## Unreleased" to "## 0.1.0 - [^"]+"/);
    assert.match(result.stderr, /re-tag/);
  });
}
test("workflow assets and all three targets match the installer and publisher", () => {
  const installer = readFileSync(join(repo, "install.sh"), "utf8");
  const publisher = readFileSync(join(repo, "npm/publish.mjs"), "utf8");
  const buildTargets = [...jobs.build.matchAll(/^            target: ([\w-]+)$/gm)].map((m) => m[1]).sort();
  const installTargets = [...installer.matchAll(/\) target=([\w-]+) ;;/g)].map((m) => m[1]).sort();
  const publishTargets = [...publisher.matchAll(/target: "([\w-]+)"/g)].map((m) => m[1]).sort();
  assert.equal(buildTargets.length, 3);
  assert.deepEqual(buildTargets, installTargets);
  assert.deepEqual(buildTargets, publishTargets);
  assert.match(jobs.build, /tag="v\$version"/);
  assert.match(installer, /tag=v\$\{tag#v\}/);
  assert.match(jobs.build, /dist="muxrift-\$tag-\$TARGET"/);
  assert.match(installer, /stem="muxrift-\$\{tag\}-\$\{target\}"/);
  assert.ok(publisher.includes('const stem = `muxrift-v${version}-${p.target}`;'));
  assert.match(jobs.build, /tar czf "\$dist.tar.gz"/);
  assert.ok(installer.includes('${base}/${stem}.tar.gz'));
  assert.ok(publisher.includes('/${stem}.tar.gz`'));
});
test("the arm64 macOS binary is smoke-tested after packaging", () => {
  const packageEnd = jobs.build.indexOf('shasum -a 256 "$dist.tar.gz"');
  const smoke = jobs.build.slice(packageEnd).match(/- name: Smoke-test macOS arm64\n        if: runner.os == 'macOS' && matrix.target == 'aarch64-apple-darwin'\n        run: target\/aarch64-apple-darwin\/release\/muxrift --version/);
  assert.ok(smoke, "execute the native arm64 binary on the macOS runner after packaging");
});
test("npm launcher source-install advice uses the git repository", () => {
  const launcher = join(repo, "npm/bin/muxrift.js");
  const result = run(process.execPath, [launcher]);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /cargo install --git https:\/\/github.com\/youdie006\/muxrift/);
});
