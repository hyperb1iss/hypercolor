import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';

const workflow = readFileSync(new URL('../../.github/workflows/release.yml', import.meta.url), 'utf8');

function stepScript(name) {
  const step = workflow.split(`      - name: ${name}\n`)[1]?.split('\n      - ')[0];
  assert.ok(step, `missing workflow step ${name}`);
  return step.split('        run: |\n')[1].split('\n')
    .filter((line) => line.startsWith('          ') || !line.trim())
    .map((line) => line.slice(10)).join('\n');
}

function validateVersion(tags, version) {
  const root = mkdtempSync(path.join(tmpdir(), 'hypercolor-release-workflow-'));
  try {
    for (const args of [
      ['init', '-q'],
      ['-c', 'user.name=Test', '-c', 'user.email=test@example.com', 'commit', '--allow-empty', '-qm', 'fixture'],
      ...tags.map((tag) => ['tag', tag]),
    ]) {
      const result = spawnSync('git', args, { cwd: root, encoding: 'utf8' });
      assert.equal(result.status, 0, result.stderr);
    }
    // Registry fixtures model an unpublished version, without network access.
    writeFileSync(path.join(root, 'curl'), '#!/bin/sh\nexit 22\n', { mode: 0o755 });
    const outputsPath = path.join(root, 'outputs');
    const result = spawnSync('bash', ['-c', stepScript('Validate release version')], {
      cwd: root,
      encoding: 'utf8',
      env: { ...process.env, PATH: `${root}:${process.env.PATH}`, INPUT_VERSION: version, GITHUB_OUTPUT: outputsPath },
    });
    const outputs = result.status === 0
      ? Object.fromEntries(readFileSync(outputsPath, 'utf8').trim().split('\n').map((line) => line.split('=', 2)))
      : {};
    return { ...result, outputs };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('stable promotion is newer than its release candidate', () => {
  const result = validateVersion(['v0.5.1', 'v0.5.2-rc.1'], '0.5.2');
  assert.equal(result.status, 0, result.stderr);
});

test('prereleases cannot follow their already-published stable version', () => {
  const result = validateVersion(['v0.5.2-rc.1', 'v0.5.2'], '0.5.2-rc.2');
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /not above the latest tag v0.5.2\n/);
});

test('a stable release starts its notes at the previous stable release, not its candidates', () => {
  const result = validateVersion(['v0.5.1', 'v0.5.2-rc.1', 'v0.5.2-rc.2'], '0.5.2');
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.outputs.from_ref, 'v0.5.1');
});

test('a release candidate starts its notes at the latest tag', () => {
  const result = validateVersion(['v0.5.1', 'v0.5.2-rc.1'], '0.5.2-rc.2');
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.outputs.from_ref, 'v0.5.2-rc.1');
});

test('a first stable release with only candidates before it starts at the latest candidate', () => {
  const result = validateVersion(['v0.1.0-rc.1'], '0.1.0');
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.outputs.from_ref, 'v0.1.0-rc.1');
});

test('prerelease sequencing remains numeric and rejects downgrades', () => {
  for (const [previous, next, passes] of [
    ['0.5.2-rc.2', '0.5.2-rc.10', true],
    ['0.5.2-beta.2', '0.5.2-rc.1', true],
    ['0.5.2-rc.10', '0.5.2-rc.2', false],
    ['0.5.2-rc.1', '0.5.2-beta.3', false],
    ['0.5.2', '0.5.1', false],
  ]) {
    const result = validateVersion([`v${previous}`], next);
    assert.equal(result.status === 0, passes, `${previous} -> ${next}: ${result.stderr}`);
  }
});

test('source CI accepts main pushes and exact release tags, excluding branch artifact runs', () => {
  const root = mkdtempSync(path.join(tmpdir(), 'hypercolor-release-source-'));
  try {
    writeFileSync(path.join(root, 'git'), `#!/bin/sh
case "$*" in
  'rev-parse HEAD') printf '%s\\n' source-commit ;;
  *'refs/tags/v0.5.2^{commit}'*) printf '%s\\n' "$RELEASE_TEST_TAG_COMMIT" ;;
  *) exit 1 ;;
esac
`, { mode: 0o755 });
    writeFileSync(path.join(root, 'gh'), `#!/bin/sh
case "$*" in
  'run list --workflow ci.yml --commit source-commit '*) printf '%s\\n' "$RELEASE_TEST_RUNS" ;;
  'api repos/owner/hypercolor/actions/runs/42 --jq '*)
    response=$(head -n 1 "$RESPONSES")
    tail -n +2 "$RESPONSES" > "$RESPONSES.next" && mv "$RESPONSES.next" "$RESPONSES"
    case "$response" in
      error) exit 1 ;;
      *) echo "$response" ;;
    esac ;;
  *) echo "Unexpected gh invocation: $*" >&2; exit 99 ;;
esac
`, { mode: 0o755 });
    writeFileSync(path.join(root, 'sleep'), '#!/bin/sh\nexit 0\n', { mode: 0o755 });
    const responses = path.join(root, 'responses');
    for (const [ref, event, tagCommit, states, passes] of [
      ['main', 'push', '', 'completed:success', true],
      ['v0.5.2', 'workflow_dispatch', 'source-commit', 'completed:success', true],
      ['v0.5.2', 'push', 'source-commit', 'completed:success', true],
      ['main', 'workflow_dispatch', '', 'completed:success', false],
      ['feature', 'workflow_dispatch', '', 'completed:success', false],
      ['v0.5.2', 'workflow_dispatch', 'different-commit', 'completed:success', false],
      ['v0.5.2', 'pull_request', 'source-commit', 'completed:success', false],
      ['v0.5.2', 'workflow_dispatch', 'source-commit', 'completed:failure', false],
      ['main', 'push', '', 'completed:failure', false],
      ['main', 'push', '', 'error error queued: in_progress: error error completed:success', true],
      ['main', 'push', '', 'in_progress: error completed:cancelled', false],
      ['main', 'push', '', 'completed:skipped', false],
      ['main', 'push', '', 'completed:', false],
      ['main', 'push', '', 'error error error completed:success', false],
    ]) {
      writeFileSync(responses, states.split(' ').join('\n') + '\n');
      const result = spawnSync('bash', ['-c', stepScript('Require passing CI for the release source')], {
        encoding: 'utf8', timeout: 3000,
        env: {
          ...process.env, PATH: `${root}:${process.env.PATH}`,
          RELEASE_TEST_RUNS: `42\t${ref}\t${event}`, RELEASE_TEST_TAG_COMMIT: tagCommit,
          GITHUB_SERVER_URL: 'https://github.com', GITHUB_REPOSITORY: 'owner/hypercolor', RESPONSES: responses,
        },
      });
      assert.ifError(result.error);
      assert.equal(result.status === 0, passes, `${ref}/${event}/${tagCommit}/${states}: ${result.stderr}`);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('signing preflight accepts complete credentials and reports only missing names', () => {
  const names = [
    'APPLE_CERTIFICATE', 'APPLE_CERTIFICATE_PASSWORD', 'APPLE_SIGNING_IDENTITY',
    'APPLE_TEAM_ID', 'APPLE_API_KEY_ID', 'APPLE_API_ISSUER', 'APPLE_API_KEY_CONTENT',
  ];
  const env = { ...process.env, ...Object.fromEntries(names.map((name) => [name, 'private-test-value'])) };
  const complete = spawnSync('bash', ['-c', stepScript('Require macOS signing credentials')], { encoding: 'utf8', env });
  assert.equal(complete.status, 0, complete.stderr);
  const missing = spawnSync('bash', ['-c', stepScript('Require macOS signing credentials')], {
    encoding: 'utf8', env: { ...env, APPLE_CERTIFICATE: '' },
  });
  assert.notEqual(missing.status, 0);
  assert.equal(missing.stderr.trim(), 'Missing required repository secret: APPLE_CERTIFICATE');
  assert.doesNotMatch(missing.stdout + missing.stderr, /private-test-value/);
});

test('dispatch resumes the prepared tag and refuses a moved tag', () => {
  const root = mkdtempSync(path.join(tmpdir(), 'hypercolor-release-dispatch-'));
  try {
    writeFileSync(path.join(root, 'git'), '#!/bin/sh\nprintf "%s\\n" "$RELEASE_TEST_CHECKOUT"\n', { mode: 0o755 });
    writeFileSync(path.join(root, 'gh'), '#!/bin/sh\nprintf "%s\\n" "$*" > "$RELEASE_TEST_DISPATCH"\n', { mode: 0o755 });
    const options = {
      encoding: 'utf8',
      env: {
        ...process.env, PATH: `${root}:${process.env.PATH}`, TAG: 'v0.5.2',
        RELEASE_COMMIT: 'prepared-commit', RELEASE_TEST_DISPATCH: path.join(root, 'dispatched'),
        RELEASE_TEST_CHECKOUT: 'moved-commit', GITHUB_STEP_SUMMARY: path.join(root, 'summary'),
      },
    };
    const result = spawnSync('bash', ['-c', stepScript('Dispatch the prepared release')], options);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /no longer points to prepared commit/);
    assert.throws(() => readFileSync(path.join(root, 'dispatched')), { code: 'ENOENT' });
    options.env.RELEASE_TEST_CHECKOUT = 'prepared-commit';
    const resumed = spawnSync('bash', ['-c', stepScript('Dispatch the prepared release')], options);
    assert.equal(resumed.status, 0, resumed.stderr);
    assert.equal(readFileSync(path.join(root, 'dispatched'), 'utf8').trim(), 'workflow run ci.yml --ref v0.5.2');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('the signing tag is never the previous version or the starting point for release notes', () => {
  for (const version of ['0.11.0', '0.11.0-rc.1']) {
    const result = validateVersion(['v0.10.0', 'verify-release'], version);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.outputs.from_ref, 'v0.10.0');
  }
});

test('a release requires a successful signing job on the pinned tag for this source', () => {
  const root = mkdtempSync(path.join(tmpdir(), 'hypercolor-release-key-'));
  try {
    writeFileSync(path.join(root, 'git'), `#!/bin/sh
case "$*" in
  'rev-parse HEAD') echo source ;;
  'rev-parse --verify refs/tags/verify-release^{commit}') echo signer ;;
  *) exit 99 ;;
esac
`, { mode: 0o755 });
    writeFileSync(path.join(root, 'gh'), `#!/bin/sh
case "$*" in
  'api -X POST '*'actions/workflows/release-signing-selftest.yml/dispatches -f ref=verify-release -f inputs[source]=source --jq .workflow_run_id') echo "$RUN_ID" ;;
  'api repos/owner/repo/actions/runs/42 --silent')
    echo lookup >> "$LOOKUPS"
    [ "$(wc -l < "$LOOKUPS")" -gt "$MISSES" ] ;;
  'run watch 42 --exit-status')
    [ "$(wc -l < "$LOOKUPS")" -gt "$MISSES" ] || exit 1
    exit "$WATCH_STATUS" ;;
  'run view 42 --json headSha,jobs') echo "$RUN" ;;
  *) exit 99 ;;
esac
`, { mode: 0o755 });
    writeFileSync(path.join(root, 'sleep'), '#!/bin/sh\n', { mode: 0o755 });
    const lookups = path.join(root, 'lookups');
    const name = 'Require a working release signing key';
    assert.ok(workflow.indexOf(name) < workflow.indexOf('Stamp release version'));
    assert.doesNotMatch(workflow, /HYPERCOLOR_RELEASE_SIGNING_KEY/);
    for (const [id, watch, headSha, conclusion, passes, misses = 0] of [
      ['42', 0, 'signer', 'success', true],
      ['42', 0, 'signer', 'success', true, 3],
      ['42', 0, 'signer', 'success', false, 1000],
      ['', 0, 'signer', 'success', false],
      ['42', 1, 'signer', 'success', false],
      ['42', 0, 'other', 'success', false],
      ['42', 0, 'signer', 'skipped', false],
    ]) {
      writeFileSync(lookups, '');
      const result = spawnSync('bash', ['-c', stepScript(name)], {
        encoding: 'utf8',
        env: {
          PATH: `${root}:${process.env.PATH}`, GITHUB_REPOSITORY: 'owner/repo', RUN_ID: id,
          WATCH_STATUS: String(watch), LOOKUPS: lookups, MISSES: String(misses),
          RUN: JSON.stringify({ headSha, jobs: [{ name: 'Verify release signing key', conclusion }] }),
        },
      });
      assert.equal(result.status === 0, passes, `${id}/${watch}/${headSha}/${conclusion}/${misses}: ${result.stderr}`);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('the configured model writes the notes', () => {
  const root = mkdtempSync(path.join(tmpdir(), 'hypercolor-release-notes-'));
  try {
    writeFileSync(path.join(root, 'git-iris'), `#!/bin/sh
printf '%s\\n' "$*" >> "$CALLS"
case "$1" in release-notes) echo notes > .github/release-notes/v1.0.0.md ;; esac
`, { mode: 0o755 });
    const calls = path.join(root, 'calls');
    const result = spawnSync('bash', ['-c', stepScript('Generate changelog and release notes with git-iris')], {
      cwd: root, encoding: 'utf8',
      env: {
        PATH: `${root}:${process.env.PATH}`, CALLS: calls, ANTHROPIC_API_KEY: 'test-key',
        GIT_IRIS_MODEL: 'chosen-model', VERSION: '1.0.0', FROM_REF: 'v0.9.0',
      },
    });
    assert.equal(result.status, 0, result.stderr);
    const [config, notes, changelog] = readFileSync(calls, 'utf8').trim().split('\n');
    assert.match(config, /^config --provider anthropic .*--model chosen-model$/);
    assert.match(notes, /^release-notes .*--from v0\.9\.0 /);
    assert.match(changelog, /^changelog .*--from v0\.9\.0 /);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('every run credits contributors between writing the notes and committing them, or stops', () => {
  const name = 'Credit outside contributors';
  const position = (step) => workflow.indexOf(`      - name: ${step}\n`);
  assert.ok(position('Generate changelog and release notes with git-iris') < position(name));
  assert.ok(position(name) < position('Create atomic release commit and tag'));
  const settings = workflow.slice(position(name)).split('        run: |')[0];
  assert.doesNotMatch(settings, /^ +(?:if|continue-on-error):/m);

  const root = mkdtempSync(path.join(tmpdir(), 'hypercolor-release-credits-'));
  try {
    writeFileSync(path.join(root, 'node'), '#!/bin/sh\nprintf "%s\\n" "$*"\nexit "$LOOKUP_STATUS"\n', { mode: 0o755 });
    for (const status of [0, 1]) {
      const result = spawnSync('bash', ['-c', stepScript(name)], {
        encoding: 'utf8',
        env: {
          PATH: `${root}:${process.env.PATH}`, LOOKUP_STATUS: String(status),
          GITHUB_REPOSITORY: 'owner/repo', FROM_REF: 'v0.9.0', VERSION: '1.0.0',
        },
      });
      assert.equal(result.status, status, result.stderr);
      assert.equal(result.stdout.trim(),
        'scripts/release-contributors.mjs --repo owner/repo --from v0.9.0 --notes .github/release-notes/v1.0.0.md');
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
