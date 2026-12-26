#!/usr/bin/env node
// Thank the outside people whose work is in a release.
//
// GitHub says who wrote each commit between two refs: its authors, its
// co-author trailers, and the author of the merged pull request that brought
// it in. The repository owner, bots and AI co-authors are left out, and
// everyone else gets one line in a Contributors section at the end of the
// notes. That section replaces any the notes already have, so names a model
// wrote never survive and a rerun never adds a second one. A release with no
// outside contributors gets no section.
//
//   node scripts/release-contributors.mjs \
//     --repo hyperb1iss/hypercolor --from v0.12.0 \
//     --notes .github/release-notes/v0.12.1.md
//
// `--to` defaults to HEAD. Without `--notes`, the section is printed instead.
// Needs `gh` with read access to the repository's pull requests.

import { spawnSync } from 'node:child_process';
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const COMMITS_PER_QUERY = 50;
const LOOKUP_ATTEMPTS = 3;

// Assistants sign commits with addresses that belong to no person. Matching
// whole addresses keeps people who work at these companies.
const ASSISTANT_EMAILS = new Set([
  'noreply@anthropic.com', 'noreply@openai.com', 'codex@openai.com', 'cursoragent@cursor.com', 'noreply@aider.chat',
]);
const ASSISTANT_LOGINS = new Set(['claude', 'codex', 'cursoragent', 'gemini-cli', 'openhands-agent']);
// Applies only to names without a GitHub account, so a person called Claude
// is still credited.
const ASSISTANT_NAME = new RegExp('^(?:openai |github |google )?'
  + '(?:nova|claude|codex|chatgpt|gpt|copilot|gemini|cursor|aider|devin)'
  + '(?:[ -](?:\\d|(?:code|cli|agent|opus|sonnet|haiku|fable|mythos|codex|pro|flash)\\b).*| \\(.*\\))?$', 'i');

const CREDITS_TITLE = new RegExp('^(?:(?:new|our|outside|community|special|first time) )?'
  + '(?:contributors|credits|thanks|thank you|acknowledge?ments)'
  + '(?: to .*| and (?:contributors|credits|thanks|acknowledge?ments))?$', 'i');

class CreditsError extends Error {}

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { encoding: 'utf8', maxBuffer: 1 << 28, ...options });
  if (result.error) throw new CreditsError(`could not run ${command}: ${result.error.message}`);
  return result;
}

function git(...args) {
  const result = run('git', args);
  if (result.status !== 0) throw new CreditsError(`git ${args[0]} failed: ${result.stderr.trim()}`);
  return result.stdout.trim();
}

/** Ask GitHub, riding out brief outages. A lookup that keeps failing stops the release. */
function graphql(query) {
  for (let attempt = 1; ; attempt += 1) {
    const result = run('gh', ['api', 'graphql', '--input', '-'], { input: JSON.stringify({ query }) });
    if (result.status === 0) return JSON.parse(result.stdout).data;
    if (attempt === LOOKUP_ATTEMPTS) {
      throw new CreditsError(`GitHub lookup failed ${attempt} times: ${result.stderr.trim()}`);
    }
    run('sleep', [String(attempt * 5)]);
  }
}

function repositoryQuery(repo, fields) {
  const [owner, name] = repo.split('/');
  return `{ repository(owner: ${JSON.stringify(owner)}, name: ${JSON.stringify(name)}) { ${fields} } }`;
}

function fetchCommits(repo, oids) {
  const commits = [];
  for (let start = 0; start < oids.length; start += COMMITS_PER_QUERY) {
    const batch = oids.slice(start, start + COMMITS_PER_QUERY);
    const { repository } = graphql(repositoryQuery(repo, batch.map((oid, index) => `
      c${index}: object(oid: "${oid}") { ... on Commit {
        oid url
        authors(first: 100) { totalCount nodes { name email user { id login name } } }
        associatedPullRequests(first: 20) { totalCount nodes {
          number url merged baseRepository { nameWithOwner } author { __typename login ... on User { id name } }
        } }
      } }`).join('')));
    batch.forEach((oid, index) => {
      const commit = repository[`c${index}`];
      if (!commit) throw new CreditsError(`GitHub does not have commit ${oid}; push it before crediting its authors`);
      for (const list of [commit.authors, commit.associatedPullRequests]) {
        if (list.totalCount > list.nodes.length) throw new CreditsError(`commit ${oid} has more people than one lookup returns`);
      }
      commits.push(commit);
    });
  }
  return commits;
}

/** The people with no commit of their own before `base`. */
function fetchNewcomers(repo, base, people) {
  const authors = people.filter(person => person.wroteCommit);
  if (authors.length === 0) return new Set();
  const { repository } = graphql(repositoryQuery(repo, `base: object(oid: "${base}") { ... on Commit {
    ${authors.map(({ id }, index) => `p${index}: history(first: 1, author: { id: ${JSON.stringify(id)} }) { totalCount }`).join('\n')}
  } }`));
  if (!repository.base) throw new CreditsError(`GitHub does not have commit ${base}, where the release starts`);
  return new Set(authors.filter((_, index) => repository.base[`p${index}`].totalCount === 0).map(({ login }) => login));
}

function reasonToLeaveOut({ login, name, email, bot }, owner) {
  if (login?.toLowerCase() === owner.toLowerCase()) return 'owner';
  if (bot || /\[bot\]$/i.test(name) || /\[bot\]@/i.test(email)) return 'bot';
  if (ASSISTANT_EMAILS.has(email?.toLowerCase()) || ASSISTANT_LOGINS.has(login?.toLowerCase())) return 'AI';
  if (!login && ASSISTANT_NAME.test(name)) return 'AI';
  return null;
}

/**
 * Work out who to thank. Someone GitHub cannot match to an account is kept
 * under the name on their commit, unless it is another name for an account
 * that is already credited.
 */
export function collectContributors(commits, repo) {
  const [owner] = repo.split('/');
  const people = new Map();
  const leftOut = new Map();
  const add = (identity, works) => {
    const { login, name } = identity;
    const reason = reasonToLeaveOut(identity, owner);
    if (reason) {
      leftOut.set(login ?? name, reason);
      return;
    }
    const key = login ? `@${login.toLowerCase()}` : name.toLowerCase();
    const person = people.get(key) ?? { login, id: identity.id, name, names: new Set(), works: new Map(), wroteCommit: false };
    for (const known of [name, identity.profileName]) if (known) person.names.add(known.toLowerCase());
    for (const work of works) person.works.set(work.url, work);
    person.wroteCommit ||= Boolean(login && identity.primary);
    people.set(key, person);
  };

  for (const commit of commits) {
    const pulls = commit.associatedPullRequests.nodes
      .filter(pull => pull.merged && pull.baseRepository?.nameWithOwner.toLowerCase() === repo.toLowerCase());
    const works = pulls.length > 0
      ? pulls.map(({ number, url }) => ({ number, url, label: `#${number}` }))
      : [{ number: Infinity, url: commit.url, label: commit.oid.slice(0, 9) }];
    commit.authors.nodes.forEach(({ name, email, user }, index) => {
      add({ login: user?.login, id: user?.id, name, profileName: user?.name, email, primary: index === 0 }, works);
    });
    pulls.forEach(({ author }, index) => {
      if (!author) return;
      add({ login: author.login, id: author.id, name: author.name, bot: author.__typename === 'Bot' }, [works[index]]);
    });
  }

  for (const [key, person] of people) {
    if (person.login) continue;
    const account = [...people.values()].find(other => other.login && other.names.has(key));
    if (!account) continue;
    for (const [url, work] of person.works) account.works.set(url, work);
    people.delete(key);
  }

  const contributors = [...people.values()]
    .map(({ login, id, name, works, wroteCommit }) => ({
      login, id, name, wroteCommit, works: [...works.values()].sort((a, b) => a.number - b.number),
    }))
    .sort((a, b) => a.works[0].number - b.works[0].number || (a.login ?? a.name).localeCompare(b.login ?? b.name));
  return { contributors, leftOut };
}

// A commit can carry any name its author likes, so it must not be able to
// add markup or mention someone.
function plainName(name) {
  return name.replace(/[@\p{Cc}\p{Cf}]/gu, '').replace(/[!-/:-?[-`{-~]/g, '\\$&').trim();
}

/** Render the section, or null when there is nobody outside the project to thank. */
export function renderContributors(contributors, newcomers = new Set()) {
  if (contributors.length === 0) return null;
  // A bare mention lets the GitHub release notify people and show their avatars.
  const lines = contributors.map(({ login, name, works }) => {
    const links = works.map(({ label, url }) => `[${label}](${url})`).join(', ');
    return `- ${login ? `@${login}` : plainName(name)}: ${links}${newcomers.has(login) ? ' (first contribution)' : ''}`;
  });
  return ['## Contributors', '', 'Thank you to the contributors whose work is in this release:', '', ...lines].join('\n');
}

/** Put `section` at the end of the notes, in place of any contributors section they already have. */
export function creditNotes(notes, section) {
  const kept = [];
  const replaced = [];
  let fence = null;
  let creditsLevel = 0;
  for (const line of notes.split('\n')) {
    const marker = line.match(/^ {0,3}(`{3,}|~{3,})/)?.[1];
    if (fence) {
      if (marker?.startsWith(fence)) fence = null;
    } else if (marker) {
      fence = marker;
    } else {
      const [, hashes, heading] = line.match(/^(#{1,6})\s+(.*?)[\s#]*$/) ?? [];
      if (hashes && !(creditsLevel && hashes.length > creditsLevel)) {
        const title = heading.replace(/[^\p{L}]+/gu, ' ').trim();
        creditsLevel = CREDITS_TITLE.test(title) ? hashes.length : 0;
      } else if (/^(?:-{3,}|\*{3,}|_{3,})\s*$/.test(line)) {
        creditsLevel = 0;
      }
    }
    (creditsLevel ? replaced : kept).push(line);
  }
  if (replaced.length === 0 && !section) return { notes, replaced: '' };
  const body = kept.join('\n').trimEnd();
  return { notes: `${section ? `${body}\n\n${section}` : body}\n`, replaced: replaced.join('\n').trim() };
}

function main(argv) {
  const { values } = parseArgs({ args: argv, options: {
    repo: { type: 'string' }, from: { type: 'string' }, to: { type: 'string', default: 'HEAD' }, notes: { type: 'string' },
  } });
  if (!/^[\w.-]+\/[\w.-]+$/.test(values.repo ?? '')) throw new CreditsError('--repo must be owner/name');
  if (!values.from) throw new CreditsError('--from is required');

  const base = git('rev-parse', '--verify', '--end-of-options', `${values.from}^{commit}`);
  const head = git('rev-parse', '--verify', '--end-of-options', `${values.to}^{commit}`);
  const oids = git('rev-list', '--reverse', `${base}..${head}`).split('\n').filter(Boolean);
  const { contributors, leftOut } = collectContributors(fetchCommits(values.repo, oids), values.repo);
  const section = renderContributors(contributors, fetchNewcomers(values.repo, base, contributors));

  const list = [...leftOut].map(([who, reason]) => `${who} (${reason})`).join(', ');
  console.error(`${oids.length} commits since ${values.from}; left out: ${list || 'nobody'}`);
  for (const { login, name } of contributors) {
    if (!login) console.error(`No GitHub account matches ${JSON.stringify(name)}; crediting that name without a mention`);
  }
  if (!values.notes) {
    console.log(section ?? 'No outside contributors');
    return;
  }
  const { notes, replaced } = creditNotes(readFileSync(values.notes, 'utf8'), section);
  if (replaced) console.error(`Replacing this section in ${values.notes}:\n${replaced}\n`);
  writeFileSync(values.notes, notes);
  console.log(section ?? 'No outside contributors');
}

if (process.argv[1] && fileURLToPath(import.meta.url) === realpathSync(process.argv[1])) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    if (error instanceof CreditsError || error.code?.startsWith?.('ERR_PARSE_ARGS')) {
      console.error(`release-contributors: ${error.message}`);
      process.exit(1);
    }
    throw error;
  }
}
