#!/usr/bin/env python3
"""Every completeness status the JVM frontend records for real bytecode, end to end.

`completeness-e2e.py` asks the acme graph, which holds three statuses. This one builds
`fixtures/states`, whose `States` class makes one call per status, with the real frontend,
saves the graph, and asks both query engines what each call's callee is:

    ANALYZED, ANALYZED_WITHOUT_CONTROL_FLOW, ABSTRACT, NATIVE, NO_BODY, EXTERNAL, EXCLUDED_BY_SCOPE,
    UNKNOWN_MEMBER, RESOLUTION_FAILED, NOT_EXPANDED, INCOMPLETE,
    DISPATCH_UNRESOLVED, DISPATCH_PARTIAL, DISPATCH_SATURATED

Three inputs cannot come out of javac and are made here: `Broken.run` gets its `iload_0`
replaced by `nop`, so its body's stack underflows and the frontend cannot convert it; `Hollow`
loses the code of its methods (`tools/StripCode.java`, with the ASM of the frontend's own jar);
and `Gone` is replaced by a class without the method `States` was compiled against. `Big` and
`Saturated` are generated, since their point is their size.

INCOMPLETE is the frontend's recovery from an OutOfMemoryError inside one body, and has a
build of its own: `states.heavy.Heavy.heavy()` (`tools/StackBomb.java`) is a valid method,
under 64 KB of code, that holds 20,000 values on the operand stack across 15,000 jumps.
Converting it keeps a copy of the stack per jump, 300 million references, so a frontend given
512 MB runs out inside that one body; it records the method INCOMPLETE and goes on to read
its neighbour and its caller. The same jar under the default heap is not built here: with
room, the body converts.

    completeness-states-e2e.py <graphite.jar> <graphite-binary> [--update]

Compares each engine's rows with `fixtures/states/expected.json`; `--update` rewrites it from
the Rust engine's answers, after which the Kotlin engine must still agree.
"""
import json, os, shutil, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
FIXTURE = os.path.join(HERE, "fixtures", "states")
CONTROL_FLOW_STATEMENTS = 2_500  # more than SootUpAdapter.MAX_CONTROL_FLOW_STATEMENTS (2,000)
SATURATING_VALUES = 70  # more than MAX_TARGETS (64) function values reaching one field
STACK_DEPTH, STACK_JUMPS = 20_000, 15_000  # 300 M stack slots to copy: well past the heap below
EXHAUSTED_HEAP = "512m"

EXHAUSTED_QUERIES = {
    # The body that ran out of memory, and its neighbour in the same class.
    "exhausted": "MATCH (m:Method) WHERE m.class = 'states.heavy.Heavy' "
                 "RETURN m.name AS method, analysisStatus(m) AS status ORDER BY method",
    # What a caller is told about each.
    "exhaustedCalls": "MATCH (c:CallSite) WHERE c.caller_class = 'states.heavy.Caller' "
                      "RETURN c.callee_name AS callee, analysisStatus(c) AS status ORDER BY callee",
    # The body that ran out of memory as a known gap of the attested domain: read in part, so whatever the
    # graph holds of it is an observation and never the whole body.
    "exhaustedKnownGaps": "UNWIND facts('graphite', 'method-body-gap', 1) AS g UNWIND g.records AS r "
                          "RETURN g.coverage AS coverage, r.method STARTS WITH 'states.heavy.Heavy.heavy(' AS heavy, "
                          "r.status AS status, r.reason AS reason, r.enumeration.key.domain AS domain",
}

# Under the scope the producer attested (`graphite:method-gap-enumeration@1`), each known method-body gap with its
# recorded status and stated reason, beside the calls the graph holds of that method.
KNOWN_GAPS = (
    "UNWIND facts('graphite', 'method-body-gap', 1) AS g UNWIND g.records AS r "
    "OPTIONAL MATCH (c:CallSite) WHERE c.caller_class + '.' + c.caller_name + c.caller_descriptor = r.method "
    "RETURN g.coverage AS coverage, r.method AS method, r.status AS status, r.reason AS reason, "
    "r.enumeration.key.domain AS domain, count(c) AS observed_calls ORDER BY method")

QUERIES = {
    # One row per call States makes: what the build knows about the callee, and about the dispatch.
    "calls": "MATCH (c:CallSite) WHERE c.caller_class = 'states.app.States' "
             "RETURN c.caller_name AS caller, c.callee_class AS cls, c.callee_name AS callee, "
             "analysisStatus(c) AS status, dispatchGap(c) AS gap ORDER BY caller, cls, callee, status, gap",
    "saturated": "MATCH (c:CallSite) WHERE c.caller_class = 'states.app.Saturated' AND c.callee_name = 'get' "
                 "RETURN c.caller_name AS caller, analysisStatus(c) AS status, dispatchGap(c) AS gap",
    # The library: the class the application reaches is read, the class that one calls is past the budget.
    "library": "MATCH (c:CallSite) WHERE c.caller_class STARTS WITH 'states.lib.' "
               "RETURN c.caller_class AS caller, c.callee_class AS cls, c.callee_name AS callee, "
               "analysisStatus(c) AS status ORDER BY caller, cls, callee",
    "methodStatus": "MATCH (m:Method) RETURN analysisStatus(m) AS status, count(*) AS n ORDER BY status",
    "callSiteStatus": "MATCH (c:CallSite) RETURN analysisStatus(c) AS status, count(*) AS n ORDER BY status",
    "dispatchGaps": "MATCH (c:CallSite) RETURN dispatchGap(c) AS gap, count(*) AS n ORDER BY gap",
    # The six listed methods are all held methods of analysed classes. Nothing of the excluded package, of the
    # library class past the budget or of a callee outside the build is listed: those are outside the domain.
    "knownGaps": KNOWN_GAPS,
}


def run(argv, **kwargs):
    out = subprocess.run(argv, capture_output=True, text=True, **kwargs)
    if out.returncode != 0:
        raise SystemExit(f"{' '.join(argv[:3])} failed ({out.returncode}): {out.stderr[-2000:]}")
    return out.stdout


def sources(root):
    return sorted(os.path.join(d, f) for d, _, fs in os.walk(root) for f in fs if f.endswith(".java"))


def generate(directory):
    """Big: one method past the control-flow limit. Saturated: one field more lambdas reach than are tracked."""
    package = os.path.join(directory, "states", "app")
    os.makedirs(package)
    body = "\n".join(f"        x += {i};" for i in range(CONTROL_FLOW_STATEMENTS))
    with open(os.path.join(package, "Big.java"), "w") as f:
        # One branch: a body without any has no control flow to leave out.
        f.write("package states.app;\n\nfinal class Big {\n    static int run(int x) {\n"
                f"        if (x < 0) x = -x;\n{body}\n        return x;\n    }}\n}}\n")
    stores = "\n".join(f"        if (pick == {i}) held = () -> \"v{i}\";" for i in range(SATURATING_VALUES))
    with open(os.path.join(package, "Saturated.java"), "w") as f:
        f.write("package states.app;\n\nimport java.util.function.Supplier;\n\npublic final class Saturated {\n"
                "    static Supplier<String> held;\n\n    public static String call(int pick) {\n"
                f"{stores}\n        return held.get();\n    }}\n}}\n")


def patch_broken(path):
    """iload_0, sipush 12345, iadd -> nop, sipush 12345, iadd: the add finds one operand."""
    data = open(path, "rb").read()
    before, after = bytes([0x1A, 0x11, 0x30, 0x39, 0x60]), bytes([0x00, 0x11, 0x30, 0x39, 0x60])
    if data.count(before) != 1:
        raise SystemExit(f"{path}: expected one 'iload_0; sipush 12345; iadd', found {data.count(before)}")
    open(path, "wb").write(data.replace(before, after))


def build_input(work, jar):
    generated, app, gone, lib = (os.path.join(work, name) for name in ("generated", "app", "gone", "lib"))
    generate(generated)
    run(["javac", "-d", lib] + sources(os.path.join(FIXTURE, "lib-src")))
    run(["javac", "-cp", lib, "-d", app] + sources(os.path.join(FIXTURE, "src")) + sources(generated))
    run(["javac", "-d", gone] + sources(os.path.join(FIXTURE, "gone-src")))
    shutil.copy(os.path.join(gone, "states", "app", "Gone.class"), os.path.join(app, "states", "app", "Gone.class"))
    patch_broken(os.path.join(app, "states", "app", "Broken.class"))
    # ASM comes from the frontend's own jar; the tool is a single source file.
    run(["java", "-cp", jar, os.path.join(FIXTURE, "tools", "StripCode.java"),
         os.path.join(app, "states", "app", "Hollow.class")])
    jars = os.path.join(work, "input")
    os.makedirs(jars)
    run(["jar", "cf", os.path.join(jars, "app.jar"), "states"], cwd=app)
    run(["jar", "cf", os.path.join(jars, "lib.jar"), "states"], cwd=lib)
    return jars


def build_exhausting_input(work, jar):
    classes = os.path.join(work, "heavy")
    run(["java", "-cp", jar, os.path.join(FIXTURE, "tools", "StackBomb.java"), classes,
         str(STACK_DEPTH), str(STACK_JUMPS)])
    run(["javac", "-cp", classes, "-d", classes] + sources(os.path.join(FIXTURE, "heavy-src")))
    target = os.path.join(work, "heavy.jar")
    run(["jar", "cf", target, "states"], cwd=classes)
    return target


def rows(argv):
    return json.loads(run(argv))["rows"]


def main():
    jar, binary = (os.path.abspath(p) for p in sys.argv[1:3])
    update = "--update" in sys.argv[3:]
    expected_path = os.path.join(FIXTURE, "expected.json")
    with tempfile.TemporaryDirectory(prefix="completeness-states-") as work:
        graph = os.path.join(work, "graph")
        # The application is states.app and states.dropped, and states.dropped is excluded; the library is
        # read as far as one class from the application's calls, so the class that one calls is the frontier.
        run(["java", "-jar", jar, "build", build_input(work, jar), "-o", graph,
             "--include", "states.app,states.dropped", "--exclude", "states.dropped",
             "--include-libs", "--dependency-reachable", "1"])
        # A second build, of the one input whose point is to exhaust the heap: its own small heap, and no exit on
        # the first OutOfMemoryError (CI sets that flag for every JVM of the job; the last one on a command line wins).
        exhausted = os.path.join(work, "exhausted")
        log = subprocess.run(
            ["java", f"-Xmx{EXHAUSTED_HEAP}", "-XX:-ExitOnOutOfMemoryError", "-jar", jar, "build",
             build_exhausting_input(work, jar), "-o", exhausted, "--include", "states.heavy", "-v"],
            capture_output=True, text=True)
        if log.returncode != 0:
            raise SystemExit(f"the build that exhausts its heap failed ({log.returncode}): {log.stderr[-2000:]}")
        recovered = "Skipping method due to OOM while building states.heavy.Heavy.heavy()" in log.stdout + log.stderr
        answers = {
            engine: {**{name: rows(argv + [graph, query, "-f", "json"]) for name, query in QUERIES.items()},
                     **{name: rows(argv + [exhausted, query, "-f", "json"]) for name, query in EXHAUSTED_QUERIES.items()}}
            for engine, argv in (("rust", [binary, "query"]), ("kotlin", ["java", "-jar", jar, "query"]))
        }
    if update:
        with open(expected_path, "w") as f:
            json.dump(answers["rust"], f, indent=2)
            f.write("\n")
    expected = json.load(open(expected_path))
    failures = 0
    if not recovered:
        failures += 1
        print("--- the frontend did not report running out of memory in states.heavy.Heavy.heavy()")
    names = list(QUERIES) + list(EXHAUSTED_QUERIES)
    for engine, answered in answers.items():
        for name in names:
            if answered[name] != expected[name]:
                failures += 1
                print(f"--- {engine} {name}\n  expected {expected[name]}\n  actual   {answered[name]}")
    observed = (expected["calls"] + expected["saturated"] + expected["library"] + expected["exhausted"]
                + expected["exhaustedCalls"])
    statuses = {row.get("status") for row in observed} - {None}
    gaps = {row.get("gap") for row in observed} - {None}
    required = {"ANALYZED", "ANALYZED_WITHOUT_CONTROL_FLOW", "ABSTRACT", "NATIVE", "NO_BODY", "EXTERNAL",
                "EXCLUDED_BY_SCOPE", "UNKNOWN_MEMBER", "RESOLUTION_FAILED", "NOT_EXPANDED", "INCOMPLETE"}
    required_gaps = {"DISPATCH_UNRESOLVED", "DISPATCH_PARTIAL", "DISPATCH_SATURATED"}
    for missing in sorted((required - statuses) | (required_gaps - gaps)):
        failures += 1
        print(f"--- the expectation no longer holds {missing}: a status this fixture exists to produce")
    # Every kind of known method-body gap is produced by real bytecode, the partly read body among them.
    reasons = {row["reason"] for row in expected["knownGaps"] + expected["exhaustedKnownGaps"]}
    for missing in sorted({"no-analyzable-bytecode", "body-not-read", "body-partly-read", "control-flow-omitted"} - reasons):
        failures += 1
        print(f"--- the expectation no longer holds a known gap of kind {missing}")
    total = len(names) * 2
    print(f"completeness-states-e2e: {total - min(failures, total)} of {total} engine answers match; "
          f"statuses {sorted(statuses)}; gaps {sorted(gaps)}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
