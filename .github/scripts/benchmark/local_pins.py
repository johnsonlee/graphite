"""Independently reproduce benchmark/src/local_query/baselines/source.rs formal pins."""

from datetime import datetime
import hashlib
import json
import os
import re
import subprocess
import sys


QUERY = '''query($endCursor: String) {
  repository(owner:"johnsonlee", name:"graphite") {
    ref(qualifiedName:"refs/heads/main") { target { oid } }
    releases(first:100, after:$endCursor) {
      totalCount
      pageInfo { hasNextPage endCursor }
      nodes { isDraft isPrerelease publishedAt tagName tagCommit { oid } }
    }
  }
}'''


def _oid(value):
    if not isinstance(value, str) or not re.fullmatch('[0-9a-f]{40}', value):
        raise ValueError('invalid Git object ID')
    return value


def _releases(pages):
    if not isinstance(pages, list) or not pages:
        raise ValueError('missing GitHub release pages')
    main = latest = total = None
    seen = 0
    cursors = set()
    for index, page in enumerate(pages):
        if 'errors' in page:
            raise ValueError('GitHub release discovery failed')
        repo = page['data']['repository']
        tip = _oid(repo['ref']['target']['oid'])
        if main is not None and main != tip:
            raise ValueError('main moved during release discovery')
        main = tip
        releases = repo['releases']
        count, nodes, info = releases['totalCount'], releases['nodes'], releases['pageInfo']
        if type(count) is not int or (total is not None and count != total):
            raise ValueError('inconsistent release count')
        total = count
        more = index + 1 < len(pages)
        if not isinstance(nodes, list) or info['hasNextPage'] is not more:
            raise ValueError('incomplete release pagination')
        cursor = info['endCursor']
        if more and (not nodes or not isinstance(cursor, str) or not cursor or cursor in cursors):
            raise ValueError('invalid release cursor')
        if more:
            cursors.add(cursor)
        seen += len(nodes)
        for release in nodes:
            draft, pre = release['isDraft'], release['isPrerelease']
            if type(draft) is not bool or type(pre) is not bool:
                raise ValueError('invalid release flags')
            if draft or pre:
                continue
            # A maintenance release may be newer than GitHub's designated latest.
            date = release['publishedAt']
            if datetime.strptime(date, '%Y-%m-%dT%H:%M:%SZ').isoformat() + 'Z' != date:
                raise ValueError('invalid release date')
            if latest is None or date > latest['publishedAt']:
                latest = release
    if seen != total or latest is None:
        raise ValueError('incomplete releases or no published stable release')
    tag = latest['tagName']
    if not isinstance(tag, str) or not tag:
        raise ValueError('missing stable tag')
    return main, _oid(latest['tagCommit']['oid']), tag


def upstream() -> tuple[str, str, str]:
    """Return the live main commit, peeled stable commit and stable release tag."""
    try:
        pages = subprocess.check_output(
            ['gh', 'api', 'graphql', '--hostname', 'github.com', '--paginate', '--slurp',
             '-f', 'query=' + QUERY], text=True)
        return _releases(json.loads(pages))
    except (OSError, subprocess.CalledProcessError, KeyError, TypeError) as exc:
        raise ValueError('failed to resolve GitHub release pins') from exc


def _git(*args, **env):
    try:
        return subprocess.check_output(
            ['git', '--no-replace-objects', '-c', 'core.hooksPath=/dev/null', *args],
            env={**os.environ, **env}, text=True, stderr=subprocess.PIPE).rstrip()
    except (OSError, subprocess.CalledProcessError) as exc:
        raise ValueError(f'git {args[0]} failed while resolving source pins') from exc


def _commit(ref):
    return _oid(_git('rev-parse', '--verify', f'{ref}^{{commit}}'))


def _tree(commit):
    return _oid(_git('rev-parse', '--verify', f'{commit}^{{tree}}'))


def resolve(head: str) -> tuple[dict, dict]:
    """Bind the exact PR checkout and both references without touching the index or refs."""
    if _oid(head) != _commit('HEAD') or _git('rev-parse', '--is-shallow-repository') != 'false':
        raise ValueError('expected a full checkout of the exact PR head')
    main, stable, tag = upstream()
    ref = 'refs/tags/' + tag
    _git('check-ref-format', ref)
    tagged = _oid(_git('show-ref', '--verify', '--hash', ref))
    if _commit(main) != main or _commit(tagged) != stable:
        raise ValueError('main or stable commit does not match GitHub')
    base = _oid(_git('merge-base', main, head))
    if base == main:
        candidate, tree = head, _tree(head)
    else:
        tree = _oid(_git('merge-tree', '--write-tree', main, head))
        identity = {
            f'GIT_{who}_{key}': value
            for who in ('AUTHOR', 'COMMITTER')
            for key, value in [('NAME', 'Graphite benchmark'), ('EMAIL', 'benchmark@example.invalid'),
                               ('DATE', '2000-01-01T00:00:00Z')]
        }
        candidate = _oid(_git(
            '-c', 'commit.gpgSign=false', 'commit-tree', tree, '-p', main, '-p', head,
            '-m', 'Temporary Graphite benchmark integration', **identity))
    pins = dict(head=head, mergeBase=base, candidate=candidate, main=main,
                stable=stable, tag=tag, tree=tree)
    return pins, dict(main=_tree(main), stable=_tree(stable), head=tree)


def fingerprint(main, stable, tag):
    return hashlib.sha256(json.dumps([main, stable, tag]).encode()).hexdigest()


def needs_measurement(base, head):
    """Only exempt known documentation and benchmark tooling on a current base."""
    if (_commit('HEAD') != _oid(head) or _commit(_oid(base)) != base
            or _git('rev-parse', '--is-shallow-repository') != 'false'
            or _git('merge-base', base, head) != base):
        raise ValueError('need the exact head and complete, current base ancestry')
    return product_diff(_git('diff', '--no-ext-diff', '--no-renames', '--ignore-submodules=none',
                             '--name-only', '-z', base, head, '--'))


def product_diff(changes):
    """Classify a complete NUL-delimited list, including both paths of any move."""
    paths = changes.split('\0')
    if paths.pop() != '' or not paths or not all(paths):
        raise ValueError('missing or incomplete change list')
    docs = {'README.md', 'README.zh.md', 'CONVENTIONS.md', 'AGENTS.md', 'CLAUDE.md',
            '.github/pull_request_template.md', '.github/scripts/README.md',
            '.github/scripts/README.zh.md', '.github/workflows/README.md', '.github/workflows/README.zh.md'}
    workflows = {'.github/workflows/benchmark.yml', '.github/workflows/benchmark-pages.yml',
                 '.github/workflows/rust.yml'}
    exempt = docs | workflows
    return any(path not in exempt
               and not path.startswith(('benchmark/', '.github/scripts/benchmark/'))
               and not (path.startswith('docs/') and path.endswith('.md')) for path in paths)


if __name__ == '__main__':
    if sys.argv[1] == '--scope':
        print('required' if needs_measurement(*sys.argv[2:]) else 'unaffected')
        sys.exit(0)
    # The hosted run can take long enough for main or a stable release to move.
    if fingerprint(*upstream()) != sys.argv[1]:
        sys.exit('Main or stable changed. Collect a fresh formal series and rerun the evidence job.')
