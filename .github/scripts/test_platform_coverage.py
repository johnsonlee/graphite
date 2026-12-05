import copy
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location('platform_coverage', Path(__file__).with_name('platform-coverage.py'))
coverage = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(coverage)

XML = '''<report name="Kover Gradle Plugin XML report for :webgraph"><package name="p">
<class name="p/C"><method name="f" desc="()V" line="1"/></class>
<sourcefile name="C.kt"><line nr="1" mi="0" ci="1"/></sourcefile></package>
<counter type="LINE" covered="1" missed="0"/></report>'''


class PlatformCoverageTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.source = dict(sha='same-sha', tree='same-tree', run='1', attempt='1')
        for platform in ('linux', 'windows', 'macos'):
            package = self.root / platform
            files = {'classes/kotlin/main/p/C.class': b'original-class-bytes',
                     'webgraph.ic': b'binary-evidence', 'reports/webgraph.xml': XML.encode()}
            if platform == 'linux':
                files.update({f'lease-children/{name}': b'child-binary-evidence'
                              for name in coverage.LEASE_CHILD_REPORTS})
            names = (coverage.WINDOWS_TESTS if platform == 'windows' else
                     coverage.MAC_TESTS if platform == 'macos' else coverage.LINUX_TESTS)
            files['tests/TEST-C.xml'] = ('<testsuite>' + ''.join(
                f'<testcase name="{name}"/>' for name in names) + '</testsuite>').encode()
            for relative, data in files.items():
                path = package / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            manifest = dict(platform=platform, source=copy.deepcopy(self.source), kover='0.9.1')
            self.seal(package, manifest)

    def seal(self, package, manifest=None):
        if manifest is None:
            manifest = json.loads((package / 'manifest.json').read_text())
        files = coverage.inventory(package)
        files.pop('manifest.json', None)
        manifest['files'] = files
        (package / 'manifest.json').write_text(json.dumps(manifest))

    def test_identical_builds_with_executed_required_tests_are_accepted(self):
        shape = coverage.verify_packages(self.root, self.source)['linux']
        self.assertEqual(({'p/C': [('f', '()V', '1')]}, [('p', 'C.kt', '1')], 1), shape)

    def test_other_source_or_workflow_run_is_rejected(self):
        for field in ('sha', 'tree', 'run'):
            with self.subTest(field=field):
                expected = dict(self.source, **{field: 'different'})
                with self.assertRaisesRegex(ValueError, 'source/run identity'):
                    coverage.verify_packages(self.root, expected)

    def test_successful_prior_attempt_is_reused_but_future_attempt_is_rejected(self):
        current = dict(self.source, attempt='2')
        self.assertEqual(1, coverage.verify_packages(self.root, current)['linux'][2])
        package = self.root / 'windows'
        manifest = json.loads((package / 'manifest.json').read_text())
        manifest['source']['attempt'] = '3'
        self.seal(package, manifest)
        with self.assertRaisesRegex(ValueError, 'future workflow attempt'):
            coverage.verify_packages(self.root, current)

    def test_even_resealed_different_class_bytes_are_rejected(self):
        package = self.root / 'windows'
        (package / 'classes/kotlin/main/p/C.class').write_bytes(b'different-valid-build')
        self.seal(package)
        with self.assertRaisesRegex(ValueError, 'class bytes differ'):
            coverage.verify_packages(self.root, self.source)

    def test_omitted_report_class_is_rejected_even_when_total_is_unchanged(self):
        package = self.root / 'macos'
        (package / 'reports/webgraph.xml').write_text(XML.replace('name="p/C"', 'name="p/Other"'))
        self.seal(package)
        with self.assertRaisesRegex(ValueError, 'report class has no original bytes'):
            coverage.verify_packages(self.root, self.source)

    def test_skipped_or_missing_required_test_is_not_execution(self):
        package = self.root / 'macos'
        for body in ('<testcase name="unrelated"/>',
                     f'<testcase name="{coverage.MAC_TESTS[0]}"><skipped/></testcase>'):
            with self.subTest(body=body):
                (package / 'tests/TEST-C.xml').write_text(f'<testsuite>{body}</testsuite>')
                self.seal(package)
                with self.assertRaisesRegex(ValueError, 'required test'):
                    coverage.verify_packages(self.root, self.source)

    def test_linux_mount_lifecycles_must_both_execute(self):
        package = self.root / 'linux'
        for omitted in coverage.LINUX_TESTS:
            for skipped in (False, True):
                with self.subTest(omitted=omitted, skipped=skipped):
                    body = ''.join(
                        f'<testcase name="{name}"/>' if name != omitted else
                        f'<testcase name="{name}"><skipped/></testcase>' if skipped else ''
                        for name in coverage.LINUX_TESTS)
                    (package / 'tests/TEST-C.xml').write_text(f'<testsuite>{body}</testsuite>')
                    self.seal(package)
                    with self.assertRaisesRegex(ValueError, 'required test'):
                        coverage.verify_packages(self.root, self.source)

    def test_linux_child_reports_cannot_be_missing_or_empty_even_if_resealed(self):
        package = self.root / 'linux'
        for name in coverage.LEASE_CHILD_REPORTS:
            report = package / 'lease-children' / name
            original = report.read_bytes()
            for empty in (False, True):
                with self.subTest(name=name, empty=empty):
                    if empty:
                        report.write_bytes(b'')
                    else:
                        report.unlink()
                    self.seal(package)
                    with self.assertRaisesRegex(ValueError, 'child report'):
                        coverage.verify_packages(self.root, self.source)
                    report.write_bytes(original)
                    self.seal(package)

    def test_missing_class_bytes_cannot_be_hidden_by_resealing(self):
        package = self.root / 'windows'
        (package / 'classes/kotlin/main/p/C.class').unlink()
        self.seal(package)
        with self.assertRaisesRegex(ValueError, 'empty class inventory'):
            coverage.verify_packages(self.root, self.source)

    def test_native_arguments_include_existing_jmh_and_zero_line_outer_support(self):
        classes = self.root / 'linux/classes'
        (classes / 'kotlin/jmh').mkdir(parents=True)
        shape = ({'p/Contract$DefaultImpls': [], 'p/Harness': []}, [], 1)
        args = coverage.report_arguments(Path('in.ic'), Path('out.xml'), Path('src'), classes, shape)
        roots = [args[i + 1] for i, arg in enumerate(args[:-1]) if arg == '--classfiles']
        included = [args[i + 1] for i, arg in enumerate(args[:-1]) if arg == '--include']
        self.assertEqual([str(classes / 'kotlin/main'), str(classes / 'kotlin/jmh')], roots)
        self.assertEqual(['p.Contract', 'p.Contract$DefaultImpls', 'p.Harness'], included)
        # Supporting the outer class must not alter the accepted report inventory.
        self.assertEqual({'p/Contract$DefaultImpls': [], 'p/Harness': []}, shape[0])

    def inline_observations(self):
        # Exact extracts of the real same-class-bytes Windows/macOS reports from
        # run46569784435. Totals are original report totals, not excerpt counts.
        observations = json.loads(Path(__file__).with_name('platform-inline-observations.json').read_text())
        return {platform: (
            {name: [tuple(method) for method in methods] for name, methods in shape['classes'].items()},
            [tuple(line) for line in shape['lines']], shape['total'])
            for platform, shape in observations['observed'].items()}

    def test_real_inline_mapping_is_retained_without_requiring_producer_shape_equality(self):
        shapes = self.inline_observations()
        self.assertEqual(10652, shapes['windows'][2])
        self.assertEqual(10651, shapes['macos'][2])
        self.assertNotEqual(shapes['windows'], shapes['macos'])
        # Windows observed the comparator mapping which macOS did not load.
        coverage.verify_merged_shape(shapes['windows'], shapes)
        with self.assertRaisesRegex(ValueError, 'lost methods'):
            coverage.verify_merged_shape(shapes['macos'], shapes)

    def test_real_inline_line_or_denominator_cannot_disappear_independently(self):
        shapes = self.inline_observations()
        classes, lines, total = shapes['windows']
        without162 = [line for line in lines if not (line[1] == 'FactBuildSession.kt' and line[2] == '162')]
        self.assertEqual(len(lines) - 1, len(without162))
        with self.assertRaisesRegex(ValueError, 'lost source lines'):
            coverage.verify_merged_shape((classes, without162, total), shapes)
        with self.assertRaisesRegex(ValueError, 'shrank LINE denominator'):
            coverage.verify_merged_shape((classes, lines, total - 1), shapes)
        # Extra native-reportable lines may increase the denominator, never reduce it.
        coverage.verify_merged_shape((classes, lines + [('p', 'Additional.kt', '1')], total + 1), shapes)

    def test_modified_artifact_is_rejected_before_merge(self):
        (self.root / 'windows/webgraph.ic').write_bytes(b'changed')
        with self.assertRaisesRegex(ValueError, 'artifact bytes'):
            coverage.verify_packages(self.root, self.source)


if __name__ == '__main__':
    unittest.main()
