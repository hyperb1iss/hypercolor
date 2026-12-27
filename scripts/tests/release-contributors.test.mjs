import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { collectContributors, creditNotes, renderContributors } from '../release-contributors.mjs';

const script = fileURLToPath(new URL('../release-contributors.mjs', import.meta.url));
const REPO = 'owner/engine';
const owner = { name: 'The Owner', email: 'owner@example.com', user: { id: 'U_owner', login: 'Owner', name: 'The Owner' } };
const ada = { name: 'Ada', email: 'ada@example.com', user: { id: 'U_ada', login: 'ada-l', name: 'Ada L' } };
const lin = { name: 'Lin', email: 'lin@example.com', user: { id: 'U_lin', login: 'lin', name: null } };

function pull(number, author, overrides = {}) {
  return {
    number, url: `https://github.com/${REPO}/pull/${number}`, merged: true, baseRepository: { nameWithOwner: REPO },
    author: author && { __typename: 'User', ...author.user }, ...overrides,
  };
}

function commit(oid, authors, pulls = []) {
  return {
    oid, url: `https://github.com/${REPO}/commit/${oid}`,
    authors: { totalCount: authors.length, nodes: authors },
    associatedPullRequests: { totalCount: pulls.length, nodes: pulls },
  };
}

function section(commits, newcomers) {
  return renderContributors(collectContributors(commits, REPO).contributors, newcomers);
}

function entries(commits) {
  return section(commits)?.split('\n').filter(line => line.startsWith('- ')) ?? [];
}

test('each outside author is thanked once, with every pull request in order', () => {
  assert.equal(section([
    commit('c1', [lin], [pull(12, lin)]),
    commit('c2', [ada], [pull(11, ada)]),
    commit('c3', [owner], [pull(10, owner)]),
    commit('c4', [ada], [pull(9, ada)]),
    commit('c5', [ada], [pull(9, ada)]),
  ], new Set(['lin'])), `## Contributors

Thank you to the contributors whose work is in this release:

- @ada-l: [#9](https://github.com/owner/engine/pull/9), [#11](https://github.com/owner/engine/pull/11)
- @lin: [#12](https://github.com/owner/engine/pull/12) (first contribution)`);
});

test('the owner, bots and AI co-authors are left out and reported', () => {
  const dependabot = { name: 'dependabot[bot]', email: '49699333+dependabot[bot]@users.noreply.github.com', user: null };
  const { contributors, leftOut } = collectContributors([
    commit('c1', [
      owner,
      { name: 'Nova (Claude Opus 5.6)', email: 'noreply@anthropic.com', user: { id: 'U_1', login: 'claude' } },
      { name: 'Euler (Codex)', email: 'noreply@openai.com', user: null },
      { name: 'OpenAI Codex', email: 'someone@example.com', user: null },
      { name: 'Nova', email: 'nova@example.com', user: null },
      { name: 'GPT-6', email: 'gpt@example.com', user: null },
      { name: 'Gemini CLI', email: 'gemini@example.com', user: null },
      { name: 'Copilot', email: '1+Copilot@users.noreply.github.com', user: null },
    ], [pull(1, owner)]),
    commit('c2', [dependabot], [pull(2, null, { author: { __typename: 'Bot', login: 'dependabot' } })]),
  ], REPO);
  assert.deepEqual(contributors, []);
  assert.deepEqual(Object.fromEntries(leftOut), {
    Owner: 'owner', claude: 'AI', 'Euler (Codex)': 'AI', 'OpenAI Codex': 'AI', Nova: 'AI', 'GPT-6': 'AI',
    'Gemini CLI': 'AI', Copilot: 'AI', 'dependabot[bot]': 'bot', dependabot: 'bot',
  });
});

test('people who share a name or an employer with an assistant are still thanked', () => {
  assert.deepEqual(entries([
    commit('c1', [{ name: 'Nova', email: 'nova@example.com', user: { id: 'U_n', login: 'nova-r', name: 'Nova' } }], [pull(1, owner)]),
    commit('c2', [{ name: 'Claude Dupont', email: 'claude@example.com', user: null }], [pull(2, owner)]),
    commit('c3', [{ name: 'Sam', email: 'sam@anthropic.com', user: null }], [pull(3, owner)]),
  ]), [
    '- @nova-r: [#1](https://github.com/owner/engine/pull/1)',
    '- Claude Dupont: [#2](https://github.com/owner/engine/pull/2)',
    '- Sam: [#3](https://github.com/owner/engine/pull/3)',
  ]);
});

test('co-authors are thanked for the pull request that carries their work', () => {
  assert.deepEqual(entries([commit('c1', [owner, ada], [pull(7, owner)])]), [
    '- @ada-l: [#7](https://github.com/owner/engine/pull/7)',
  ]);
});

test('a commit email without an account still credits the pull request author, once', () => {
  const unlinked = { name: 'Ada', email: 'ada@laptop.local', user: null };
  for (const authors of [[unlinked], [ada, unlinked], [unlinked, owner]]) {
    assert.deepEqual(entries([commit('c1', authors, [pull(7, { user: { ...ada.user, name: 'Ada' } })])]), [
      '- @ada-l: [#7](https://github.com/owner/engine/pull/7)',
    ]);
  }
});

test('someone without an account keeps their name but cannot add markup or mentions', () => {
  const [entry] = entries([commit('0123456789abcdef', [{ name: '@ada [x](http://evil) <b>', email: 'a@example.com', user: null }])]);
  assert.equal(entry, '- ada \\[x\\]\\(http\\:\\/\\/evil\\) \\<b\\>: '
    + '[012345678](https://github.com/owner/engine/commit/0123456789abcdef)');
});

test('only merged pull requests in this repository count', () => {
  assert.deepEqual(entries([commit('abcdef0123456789', [ada], [
    pull(1, lin, { merged: false }), pull(2, lin, { baseRepository: { nameWithOwner: 'lin/engine' } }),
  ])]), ['- @ada-l: [abcdef012](https://github.com/owner/engine/commit/abcdef0123456789)']);
});

const credits = '## Contributors\n\nThank you:\n\n- @ada-l: #1';

test('the section replaces whatever credits the notes already have', () => {
  const body = '# Notes 1.0\n\n## Fixes\n\n- One';
  for (const existing of [
    '## 👥 Contributors\n\n- Stefanie Jane\n- Valentine', '## Contributors\n- Someone', '### **Thanks to our contributors**\n\nHi',
    '## Special Thanks ##\n\n### People\n\n- Someone', credits,
  ]) {
    const { notes, replaced } = creditNotes(`${body}\n\n${existing}`, credits);
    assert.equal(notes, `${body}\n\n${credits}\n`, existing);
    assert.equal(replaced, existing);
    assert.equal(creditNotes(`${body}\n\n${existing}\n`, null).notes, `${body}\n`, existing);
  }
});

test('hand edits around the section survive a rerun', () => {
  const first = creditNotes('# Notes\n\n## Fixes\n\n- One', credits).notes;
  const edited = `${first.replace('- One', '- One, reworded')}\n## Upgrade notes\n\n- Replug it\n`;
  const { notes } = creditNotes(edited, credits);
  assert.equal(notes, `# Notes\n\n## Fixes\n\n- One, reworded\n\n## Upgrade notes\n\n- Replug it\n\n${credits}\n`);
  assert.equal(creditNotes(notes, credits).notes, notes);
});

test('notes stacked above older notes end up with one section', () => {
  const { notes } = creditNotes(`# New\n\n${credits}\n\n---\n\n# Old\n\n- Two\n\n${credits}\n`, credits);
  assert.equal(notes, `# New\n\n---\n\n# Old\n\n- Two\n\n${credits}\n`);
});

test('headings that only look like credits are kept', () => {
  const body = '# Notes\n\n## Contributor docs\n\n- One\n\n## Credits and licenses\n\n- Two\n\n```md\n## Contributors\n```\n';
  assert.deepEqual(creditNotes(body, null), { notes: body, replaced: '' });
  assert.equal(creditNotes(body, credits).notes, `${body}\n${credits}\n`);
});

/** Run the script in a repository with two commits, against `gh` answers served in order. */
function runScript(answers, args = []) {
  const root = mkdtempSync(path.join(tmpdir(), 'hypercolor-release-contributors-'));
  try {
    const git = (...rest) => {
      const result = spawnSync('git', ['-c', 'user.name=Test', '-c', 'user.email=test@example.com', ...rest], { cwd: root, encoding: 'utf8' });
      assert.equal(result.status, 0, result.stderr);
      return result.stdout.trim();
    };
    git('init', '-q');
    git('commit', '--allow-empty', '-qm', 'base');
    git('tag', 'v1.0.0');
    git('commit', '--allow-empty', '-qm', 'change');
    const head = git('rev-parse', 'HEAD');
    const bin = path.join(root, 'bin');
    mkdirSync(bin);
    writeFileSync(path.join(bin, 'gh'), `#!/bin/sh
calls=$(ls "${bin}" | grep -c '^query-')
cat > "${bin}/query-$calls"
[ -f "${bin}/answer-$calls" ] || { echo 'gh: HTTP 502' >&2; exit 1; }
cat "${bin}/answer-$calls"
`, { mode: 0o755 });
    writeFileSync(path.join(bin, 'sleep'), '#!/bin/sh\n', { mode: 0o755 });
    answers.forEach((answer, index) => {
      if (answer) writeFileSync(path.join(bin, `answer-${index}`), JSON.stringify({ data: { repository: answer(head) } }));
    });
    const notesPath = path.join(root, 'notes.md');
    writeFileSync(notesPath, '# Notes\n\n## Contributors\n\n- Invented Person\n');
    const result = spawnSync('node', [script, '--repo', REPO, '--from', 'v1.0.0', '--notes', notesPath, ...args], {
      cwd: root, encoding: 'utf8', env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
    });
    return {
      ...result, notes: readFileSync(notesPath, 'utf8'),
      queries: readdirSync(bin).filter(name => name.startsWith('query-')).length,
    };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const adaCommit = head => ({ c0: commit(head, [ada], [pull(3, ada)]) });
const adaNotes = suffix => `# Notes

## Contributors

Thank you to the contributors whose work is in this release:

- @ada-l: [#3](https://github.com/owner/engine/pull/3)${suffix}
`;

test('the script marks a first contribution from the history before the release', () => {
  for (const [totalCount, suffix] of [[0, ' (first contribution)'], [4, '']]) {
    const result = runScript([adaCommit, () => ({ base: { p0: { totalCount } } })]);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.notes, adaNotes(suffix));
    assert.match(result.stderr, /Replacing this section .*\n## Contributors\n\n- Invented Person/);
  }
});

test('the script rides out a brief outage and stops on a lasting one', () => {
  const recovered = runScript([null, adaCommit, () => ({ base: { p0: { totalCount: 1 } } })]);
  assert.equal(recovered.status, 0, recovered.stderr);
  assert.equal(recovered.notes, adaNotes(''));

  for (const answers of [[], [adaCommit]]) {
    const failed = runScript(answers);
    assert.equal(failed.status, 1);
    assert.match(failed.stderr, /GitHub lookup failed 3 times: gh: HTTP 502/);
    assert.match(failed.notes, /Invented Person/);
    assert.equal(failed.queries, answers.length + 3);
  }
});

test('the script refuses answers that could hide someone', () => {
  const crowded = head => {
    const answer = adaCommit(head);
    answer.c0.authors.totalCount = 101;
    return answer;
  };
  for (const [answers, message] of [
    [[() => ({ c0: null })], /GitHub does not have commit [0-9a-f]{40}/],
    [[crowded], /more people than one lookup returns/],
    [[adaCommit, () => ({ base: null })], /where the release starts/],
  ]) {
    const result = runScript(answers);
    assert.equal(result.status, 1);
    assert.match(result.stderr, message);
  }
  assert.match(runScript([], ['--from', 'v9.9.9']).stderr, /git rev-parse failed/);
});
