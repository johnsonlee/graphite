#!/usr/bin/env python3
"""Merge only webgraph's same-build platform evidence with native Kover 0.9.1."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import xml.etree.ElementTree as ET

MODULES = ('core', 'cypher', 'explore', 'ir', 'query', 'sootup', 'webgraph')
WINDOWS_TESTS = (
    'acquiredHandleIsReleasedOnceEvenWhenIdentificationFails',
    'failedIdentificationRetainsItsCauseWhenCleanupAlsoFails',
    'missingPathReportsCreateFileFailureWithPathAndWin32Code',
    'fileRejectedAsDirectoryRetainsContentsAndCanBePinnedAsFile',
    'nativeDeviceWithoutFileInformationIsRejectedWithoutBreakingRegularFileIdentity',
    'positionalIndexesKeepWireBytesForHolesDuplicatesAndInterleavedTags',
    'invalidSizePreservesExistingIndexBeforeOpeningIt',
    'headerFailurePropagatesTheOriginalErrorAndReleasesTheChannel',
    'rejectedWritesKeepEveryByteInsideTheDeclaredExtent',
    'sameSourceQualifiedSaveChecksTheDirectoryObjectEvenWhenAllFilesAreHardLinks',
    'retainedDatasetReadsItsGenerationAfterTwoExclusiveDirectoryRenames',
    'physicalCopyAndSealPreserveInterprocessWriterExclusion',
    'competingLockInstallationPreservesTheExistingMarker',
    'carrierSelectsTheOneDeclaredFlatGeneration',
    'flatPreparationKeepsAReadableAndCommittedUpdatesSelectExactlyOneGeneration',
    'cancelledPreparationPreservesFlatDataAndUnrecognizedControls',
    'flatGraphWithAbandonedPreparationAndAttachmentsCanBeResavedAndRebuilt',
    'captureReselectsOnlyAfterObservedCarrierSwitch',
    'missingNestedAndMalformedCarriersNeverFallBackToLegacyFiles',
    'atomicCarrierReplacementKeepsEagerFactSnapshot',
    'atomicCarrierReplacementKeepsMappedFactSnapshot',
    'ordinaryOpenStreamReadsOriginalBytesAcrossCarrierReplacementOrExplicitDenial',
    'deniedWindowsCarrierReplacementPreservesBothFiles',
    'unsupportedAtomicCarrierReplacementLeavesOriginalGenerationReadable',
    'sameSourceFactSaveIsIdempotentAndRejectsUnrelatedChangesOrDifferentTargets',
)
LINUX_TESTS = (
    'unsupportedUnixViewFallsBackToUsablePrivateLeaseWithoutChangingExistingFiles',
    'liveManagedClosePreservesMountedDataAndLaterReclaims',
    'liveFallbackClosePreservesMountedDataAndLaterRemoves',
)
LEASE_CHILD_REPORTS = ('lease-mount-managed.ic', 'lease-mount-fallback.ic', 'lease-mount-provider.ic')
MAC_TESTS = (
    'nativeLockRefusesSymlinksAndRemainsExclusiveUntilReleased',
    'streamsExactBytesAndResetsBetweenFiles',
)
CLASS_ROOTS = tuple(f'{language}/{source_set}' for language in ('kotlin', 'java')
                    for source_set in ('main', 'jmh'))
CLI_SHA = '9bbb9ccc03ccd0bdf917c2a0810edde9835447f0affd630a6bdfd89c3ace579a'


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def git(*args):
    return subprocess.check_output(['git', *args], text=True).strip()


def identity():
    require(not git('status', '--porcelain', '--untracked-files=no'), 'Dirty tracked sources')
    sha = git('rev-parse', 'HEAD')
    require(sha == os.environ['GITHUB_SHA'], 'Checkout differs from workflow SHA')
    return dict(sha=sha, tree=git('rev-parse', 'HEAD^{tree}'),
                run=os.environ['GITHUB_RUN_ID'], attempt=os.environ['GITHUB_RUN_ATTEMPT'])


def inventory(directory):
    return {p.relative_to(directory).as_posix(): digest(p)
            for p in sorted(directory.rglob('*')) if p.is_file()}


def check_tests(directory, platform):
    cases = [case for p in directory.glob('*.xml')
             for case in ET.parse(p).getroot().iter('testcase')]
    require(cases, f'{platform}: no JUnit evidence')
    require(all(c.find('failure') is None and c.find('error') is None for c in cases),
            f'{platform}: failed tests')
    required = WINDOWS_TESTS if platform == 'windows' else MAC_TESTS if platform == 'macos' else LINUX_TESTS
    for name in required:
        matches = [c for c in cases if c.get('name') == name]
        require(len(matches) == 1 and matches[0].find('skipped') is None,
                f'{platform}: missing, duplicate or skipped required test {name}')


def report_shape(path):
    root = ET.parse(path).getroot()
    require(root.tag == 'report' and root.get('name') == 'Kover Gradle Plugin XML report for :webgraph',
            f'Wrong report identity: {path}')
    classes = {}
    for package in root.findall('package'):
        for cls in package.findall('class'):
            name = cls.attrib['name']
            require(name not in classes, f'Duplicate class {name}')
            classes[name] = sorted((m.attrib['name'], m.attrib['desc'], m.get('line'))
                                   for m in cls.findall('method'))
    lines = sorted((p.attrib['name'], s.attrib['name'], line.attrib['nr'])
                   for p in root.findall('package') for s in p.findall('sourcefile')
                   for line in s.findall('line'))
    counters = [c for c in root.findall('counter') if c.get('type') == 'LINE']
    require(classes and lines and len(counters) == 1, f'Incomplete report: {path}')
    total = int(counters[0].attrib['covered']) + int(counters[0].attrib['missed'])
    return classes, lines, total


def copy(source, target):
    require(source.is_file() and source.stat().st_size > 0, f'Missing/empty input: {source}')
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, target)


def pack(platform, output):
    require(not output.exists(), f'Refusing existing package {output}')
    source = identity()
    require('id("org.jetbrains.kotlinx.kover") version "0.9.1"' in
            Path('frontend/jvm/webgraph/build.gradle.kts').read_text(), 'Kover version changed')
    output.mkdir(parents=True)
    build = Path('frontend/jvm/webgraph/build')
    copy(build / 'reports/kover/platform.ic', output / 'webgraph.ic')
    if platform == 'linux':
        for name in LEASE_CHILD_REPORTS:
            copy(build / 'kover/bin-reports' / name, output / 'lease-children' / name)
    for relative in CLASS_ROOTS:
        directory = build / 'classes' / relative
        for path in directory.rglob('*.class'):
            copy(path, output / 'classes' / path.relative_to(build / 'classes'))
    require(any((output / 'classes').rglob('*.class')), 'Missing original classes')
    for path in (build / 'test-results/test').glob('*.xml'):
        copy(path, output / 'tests' / path.name)
    check_tests(output / 'tests', platform)
    for module in MODULES if platform == 'linux' else ('webgraph',):
        copy(Path(f'frontend/jvm/{module}/build/reports/kover/report.xml'),
             output / 'reports' / f'{module}.xml')
    report_shape(output / 'reports/webgraph.xml')
    (output / 'manifest.json').write_text(json.dumps(dict(
        source=source, platform=platform, kover='0.9.1', files=inventory(output)), indent=2) + '\n')


def verify(package, platform, source):
    manifest = json.loads((package / 'manifest.json').read_text())
    recorded = manifest['source']
    require(recorded.keys() == source.keys() and
            all(recorded[k] == source[k] for k in ('sha', 'tree', 'run')),
            f'{platform}: wrong source/run identity')
    require(str(recorded['attempt']).isdigit() and str(source['attempt']).isdigit() and
            1 <= int(recorded['attempt']) <= int(source['attempt']),
            f'{platform}: invalid or future workflow attempt')
    require(manifest['platform'] == platform and manifest['kover'] == '0.9.1', 'Wrong producer')
    actual = inventory(package)
    actual.pop('manifest.json')
    require(actual == manifest['files'], f'{platform}: changed/missing artifact bytes')
    require((package / 'webgraph.ic').stat().st_size > 0, f'{platform}: empty binary report')
    check_tests(package / 'tests', platform)
    if platform == 'linux':
        for name in LEASE_CHILD_REPORTS:
            report = package / 'lease-children' / name
            require(report.is_file() and report.stat().st_size > 0, f'Missing/empty child report: {name}')
    classes = inventory(package / 'classes')
    shape = report_shape(package / 'reports/webgraph.xml')
    require(classes, f'{platform}: empty class inventory')
    for name in shape[0]:
        require(any(f'{relative}/{name}.class' in classes for relative in CLASS_ROOTS),
                f'{platform}: report class has no original bytes: {name}')
    return classes, shape


def verify_packages(packages, source):
    baseline = None
    shapes = {}
    for platform in ('linux', 'windows', 'macos'):
        current = verify(packages / platform, platform, source)
        require(current[0], f'{platform}: empty class inventory')
        if baseline is None:
            baseline = current
        else:
            require(current[0] == baseline[0], f'{platform}: original class bytes differ')
            require(current[1][0].keys() == baseline[1][0].keys(),
                    f'{platform}: report class inventory differs')
        shapes[platform] = current[1]
    return shapes


def verify_merged_shape(merged, producers):
    # Kover may map an instrumented inline comparator into its enclosing source
    # only on a platform that loaded it. Class bytes remain identical, but the
    # producer's method/line inventory need not be identical. Never discard any
    # observed mapping or shrink a producer's denominator when merging them.
    for platform, original in producers.items():
        require(merged[0].keys() == original[0].keys(),
                f'{platform}: native merge changed report class inventory')
        for name, methods in original[0].items():
            require(set(methods) <= set(merged[0][name]),
                    f'{platform}: native merge lost methods in {name}')
        require(set(original[1]) <= set(merged[1]),
                f'{platform}: native merge lost source lines')
        # Native Kover, not a union of source-file line numbers, owns the count:
        # multiple reported classes can share a source line.
        require(merged[2] >= original[2],
                f'{platform}: native merge shrank LINE denominator')


def report_arguments(binary, output, sources, classes, shape):
    args = ['report', str(binary), '--src', str(sources), '--xml', str(output),
            '--title', 'Kover Gradle Plugin XML report for :webgraph']
    for relative in CLASS_ROOTS:
        directory = classes / relative
        if directory.exists():
            args += ['--classfiles', str(directory)]
    # Native Kotlin analysis needs outer containers even when they have zero reportable
    # lines (e.g. interfaces hosting DefaultImpls). The final class-set check
    # still rejects newly reported classes; these are analysis support only.
    includes = set(shape[0])
    for name in shape[0]:
        while '$' in name:
            name = name.rsplit('$', 1)[0]
            includes.add(name)
    for name in sorted(includes):
        require('*' not in name and '?' not in name, 'Unexpected wildcard class name')
        args += ['--include', name.replace('/', '.')]
    return args


def merge(packages, cli):
    shapes = verify_packages(packages, identity())
    require(digest(cli) == CLI_SHA, 'Wrong Kover CLI bytes')
    command = ['java', '-Xmx4g', '-jar', str(cli)]
    merged = packages / 'combined.ic'
    subprocess.run(command + ['merge', *[str(packages / p / 'webgraph.ic')
                                        for p in ('linux', 'windows', 'macos')],
                              *[str(packages / 'linux/lease-children' / name) for name in LEASE_CHILD_REPORTS],
                              '--target', str(merged)], check=True)
    output = packages / 'merged-webgraph.xml'
    args = report_arguments(merged, output, Path('frontend/jvm/webgraph/src/main'),
                            packages / 'linux/classes', shapes['linux'])
    subprocess.run(command + args, check=True)
    verify_merged_shape(report_shape(output), shapes)
    for module in MODULES:
        original = packages / 'linux/reports' / f'{module}.xml'
        target = Path(f'frontend/jvm/{module}/build/reports/kover/report.xml')
        copy(output if module == 'webgraph' else original, target)
        if module != 'webgraph':
            require(digest(target) == digest(original), f'{module}: original XML changed')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    packing = commands.add_parser('pack')
    packing.add_argument('platform', choices=['linux', 'windows', 'macos'])
    packing.add_argument('output', type=Path)
    merging = commands.add_parser('merge')
    merging.add_argument('packages', type=Path)
    merging.add_argument('cli', type=Path)
    args = parser.parse_args()
    if args.command == 'pack':
        pack(args.platform, args.output)
    else:
        merge(args.packages, args.cli)


if __name__ == '__main__':
    main()
