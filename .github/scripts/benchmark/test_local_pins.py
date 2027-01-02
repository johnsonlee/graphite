"""Offline tests of release discovery and the formal benchmark integration commit."""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import local_pins


MAIN = 'a' * 40
STABLE = 'b' * 40


def release(tag, day, **flags):
    return dict(tagName=tag, tagCommit={'oid': STABLE}, publishedAt=f'2026-01-{day:02}T00:00:00Z',
                isDraft=flags.get('draft', False), isPrerelease=flags.get('pre', False))


def page(nodes, more=False, total=None, main=MAIN, cursor='next'):
    releases = dict(nodes=nodes, totalCount=len(nodes) if total is None else total,
                    pageInfo=dict(hasNextPage=more, endCursor=cursor))
    return {'data': {'repository': {'ref': {'target': {'oid': main}}, 'releases': releases}}}


class UpstreamTest(unittest.TestCase):
    def test_incomplete_path_lists_never_claim_unaffected(self):
        for changes in ('', '\0', 'README.md', 'README.md\0\0'):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                local_pins.product_diff(changes)

    @patch.dict(os.environ, GH_TOKEN='offline')
    @patch('subprocess.check_output')
    def test_maintenance_release_on_later_page_wins_over_higher_version(self, gh):
        gh.return_value = json.dumps([
            page([release('v3', 2), release('v4', 4, draft=True)], True, 4),
            page([release('v4-rc', 5, pre=True), release('v2.9', 3)], total=4),
        ])
        self.assertEqual((MAIN, STABLE, 'v2.9'), local_pins.upstream())
        self.assertEqual(['gh', 'api', 'graphql', '--hostname', 'github.com', '--paginate',
                          '--slurp', '-f', 'query=' + local_pins.QUERY], gh.call_args.args[0])

    @patch.dict(os.environ, GH_TOKEN='offline')
    @patch('subprocess.check_output')
    def test_malformed_incomplete_or_unstable_pages_fail_closed(self, gh):
        nodes = [release('v2', 2)]
        first = page(nodes, True, 2)
        for pages in (
            [], [None], [dict(page(nodes), errors=[{}])], [first], [page(nodes, total=2)],
            [page(nodes), page(nodes)], [first, page(nodes, total=2, main=STABLE)],
            [first, page(nodes, total=1)], [page(nodes, True, 2, cursor=None), page(nodes, total=2)],
            [page(nodes, True, 3), page(nodes, True, 3), page(nodes, total=3)],
            [page(nodes, main='main')], [page([release('v3', 3, draft=True)])],
            [page([release('v2', 2, pre=0)])], [page([dict(nodes[0], tagCommit=None)])],
            [page([dict(nodes[0], publishedAt='later')])], [page([release('', 2)])],
        ):
            with self.subTest(pages=pages), self.assertRaises(ValueError):
                gh.return_value = json.dumps(pages)
                local_pins.upstream()


def git(*args):
    return subprocess.check_output(['git', *args], text=True).rstrip()


def commit(path, text):
    Path(path).write_text(text)
    git('add', path)
    git('commit', '-qm', text)
    return git('rev-parse', 'HEAD')


class ResolutionTest(unittest.TestCase):
    def setUp(self):
        repo = tempfile.TemporaryDirectory()
        self.addCleanup(repo.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(repo.name)
        git('init', '-q', '-b', 'main')
        git('config', 'user.name', 'Graphite test')
        git('config', 'user.email', 'test@example.invalid')
        git('config', 'commit.gpgSign', 'false')
        self.stable = commit('shared', 'released')
        git('tag', '-a', 'v1', '-m', 'annotated')
        self.main = commit('shared', 'current')
        upstream = patch.object(local_pins, 'upstream', return_value=(self.main, self.stable, 'v1'))
        self.upstream = upstream.start()
        self.addCleanup(upstream.stop)

    def test_scope_uses_the_whole_diff_and_both_sides_of_moves(self):
        scope = local_pins.needs_measurement
        Path('benchmark/src').mkdir(parents=True)
        docs = commit('README.md', 'guide')
        self.assertFalse(scope(self.main, docs))
        tools = commit('benchmark/src/local_query.rs', 'controller')
        self.assertFalse(scope(docs, tools))
        self.assertFalse(scope(self.main, tools))
        product = commit('shared', 'new behavior')
        self.assertTrue(scope(self.main, product))
        git('mv', 'shared', 'benchmark/moved')
        git('commit', '-qm', 'move into benchmark')
        moved = git('rev-parse', 'HEAD')
        self.assertTrue(scope(product, moved))
        git('mv', 'benchmark/moved', 'shared')
        git('commit', '-qm', 'move out of benchmark')
        restored = git('rev-parse', 'HEAD')
        self.assertTrue(scope(moved, restored))
        git('rm', 'shared')
        git('commit', '-qm', 'delete product')
        self.assertTrue(scope(restored, git('rev-parse', 'HEAD')))

    def test_scope_fails_closed_without_a_current_base_or_exact_checkout(self):
        head = commit('README.md', 'docs')
        for base, tip in [(MAIN, head), (self.main, self.main), (head, head)]:
            with self.assertRaises(ValueError):
                local_pins.needs_measurement(base, tip)
        git('checkout', '-qb', 'other', self.stable)
        with self.assertRaises(ValueError):
            local_pins.needs_measurement(self.main, commit('README.md', 'divergent'))

    def test_product_and_unknown_paths_cannot_hide_in_a_tooling_diff(self):
        Path('benchmark/pages').mkdir(parents=True)
        Path('backend/storage/src').mkdir(parents=True)
        docs = commit('benchmark/pages/index.html', 'report')
        self.assertFalse(local_pins.needs_measurement(self.main, docs))
        product = commit('backend/storage/src/graph.rs', 'reader')
        self.assertTrue(local_pins.needs_measurement(self.main, product))
        for path in ('Cargo.lock', 'benchmark-new', 'README.md\nproduct', 'backend/storage/src/query.rs'):
            with self.subTest(path=path):
                base = git('rev-parse', 'HEAD')
                self.assertTrue(local_pins.needs_measurement(base, commit(path, 'changed')))

    def check_pins(self, head, base, candidate, tree):
        expected = dict(head=head, mergeBase=base, candidate=candidate, main=self.main,
                        stable=self.stable, tag='v1', tree=tree)
        trees = dict(main=git('rev-parse', 'main^{tree}'),
                     stable=git('rev-parse', 'v1^{tree}'), head=tree)
        self.assertEqual((expected, trees), local_pins.resolve(head))
        self.assertEqual(head, git('rev-parse', 'HEAD'))

    def test_current_uses_head_and_peels_annotated_tag(self):
        git('checkout', '-qb', 'feature')
        head = commit('feature', 'added')
        self.check_pins(head, self.main, head, git('rev-parse', 'HEAD^{tree}'))

    def test_divergent_reproduces_exact_formal_commit_without_changing_checkout(self):
        git('checkout', '-qb', 'feature', self.stable)
        head = commit('feature', 'added')
        tree = git('merge-tree', '--write-tree', self.main, head)
        actor = 'Graphite benchmark <benchmark@example.invalid> 946684800 +0000'
        raw = (f'tree {tree}\nparent {self.main}\nparent {head}\nauthor {actor}\ncommitter {actor}\n\n'
               'Temporary Graphite benchmark integration\n')
        expected = subprocess.check_output(
            ['git', 'hash-object', '-t', 'commit', '--stdin'], input=raw, text=True).strip()
        self.check_pins(head, self.stable, expected, tree)
        self.assertEqual('current', git('show', expected + ':shared'))
        self.assertEqual('added', git('show', expected + ':feature'))
        self.assertEqual('', git('status', '--porcelain'))
        with self.assertRaisesRegex(ValueError, 'merge-tree'):
            local_pins.resolve(commit('shared', 'conflict'))

    def test_rejects_stale_checkout_missing_main_and_wrong_or_missing_tags(self):
        for head, main, stable, tag in (
            ('HEAD', self.main, self.stable, 'v1'), (self.stable, self.main, self.stable, 'v1'),
            (self.main, MAIN, self.stable, 'v1'), (self.main, self.main, self.main, 'v1'),
            (self.main, self.main, self.stable, 'missing'),
            (self.main, self.main, self.stable, 'v1^{commit}'),
        ):
            self.upstream.return_value = main, stable, tag
            with self.subTest(head=head, main=main, stable=stable, tag=tag), self.assertRaises(ValueError):
                local_pins.resolve(head)


if __name__ == '__main__':
    unittest.main()
