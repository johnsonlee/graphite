#!/usr/bin/env python3
"""The dependency-injection view, end to end: annotated bytecode -> saved graph -> service.

    wiring-e2e.py <graphite.jar> <graphite-binary> [--update]

Compiles `fixtures/wiring` (application classes annotated with stand-ins that carry the real
names of Spring's and JSR-330's annotations), builds it with the JVM frontend, and asks the
Rust service for the wiring through its MCP tool, which calls the REST route a client would.
The answer is compared with `fixtures/wiring/expected.json`, and every way an injection point
can be filled must be in it: unique, qualified, preferred, ambiguous, unresolved, external.
The frontend knows no framework: it records the annotations, and the view reads them.
"""
import json, os, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
FIXTURE = os.path.join(HERE, "fixtures", "wiring")
RESOLUTIONS = {"unique", "qualified", "preferred", "ambiguous", "unresolved", "external"}


def run(argv, **kwargs):
    out = subprocess.run(argv, capture_output=True, text=True, **kwargs)
    if out.returncode != 0:
        raise SystemExit(f"{' '.join(argv[:3])} failed ({out.returncode}): {out.stderr[-2000:]}")
    return out.stdout


class Mcp:
    def __init__(self, argv):
        self.proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.next_id = 1
        self.request("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
                                    "clientInfo": {"name": "wiring-e2e", "version": "0"}})
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def send(self, message):
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()

    def request(self, method, params):
        self.send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        self.next_id += 1
        answer = json.loads(self.proc.stdout.readline())
        if "error" in answer:
            raise SystemExit(f"{method}: {answer['error']}")
        return answer["result"]

    def tool(self, name, arguments):
        result = self.request("tools/call", {"name": name, "arguments": arguments})
        if result.get("isError"):
            raise SystemExit(f"{name}: {result}")
        return json.loads(result["content"][0]["text"])

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(timeout=30)


def main():
    jar, binary = (os.path.abspath(p) for p in sys.argv[1:3])
    update = "--update" in sys.argv[3:]
    expected_path = os.path.join(FIXTURE, "expected.json")
    with tempfile.TemporaryDirectory(prefix="wiring-e2e-") as work:
        classes, graph = os.path.join(work, "classes"), os.path.join(work, "wiring")
        sources = sorted(os.path.join(d, f) for d, _, fs in os.walk(os.path.join(FIXTURE, "src"))
                         for f in fs if f.endswith(".java"))
        run(["javac", "-d", classes] + sources)
        run(["jar", "cf", os.path.join(work, "wiring.jar"), "."], cwd=classes)
        run(["java", "-jar", jar, "build", os.path.join(work, "wiring.jar"), "-o", graph, "--include", "wiring.app"])
        mcp = Mcp([binary, "mcp", "--graph", f"wiring:{graph}"])
        try:
            routes = mcp.tool("endpoints", {})["results"][0]["data"]["endpoints"]
            triples = [(r["httpMethod"], r["path"], r["signature"]) for r in routes]
            if triples != [
                ("GET", "/by-id", "wiring.app.OrderController.lookup(int)"),
                ("GET", "/by-name", "wiring.app.OrderController.lookup(java.lang.String)"),
                ("GET", "/orders", "wiring.app.OrderController.handle(int)"),
                ("GET", "/status", "wiring.app.OrderController.status()"),
            ]:
                raise SystemExit(f"Unexpected overloaded endpoints: {triples}")
            answers = {
                "injections": mcp.tool("injections", {"graph_id": "wiring"}),
                "ofReports": mcp.tool("injections", {"graph_id": "wiring", "class_name": "wiring.app.Reports"}),
                "frameworks": mcp.tool("capabilities", {})["frameworks"],
            }
        finally:
            mcp.close()
    if update:
        with open(expected_path, "w") as f:
            json.dump(answers, f, indent=2)
            f.write("\n")
    expected = json.load(open(expected_path))
    failures = 0
    for name, answer in answers.items():
        if answer != expected[name]:
            failures += 1
            print(f"--- {name}\n  expected {json.dumps(expected[name])}\n  actual   {json.dumps(answer)}")
    # The application's own stereotype makes Checkout a bean and is not one itself.
    types = {bean["type"] for bean in expected["injections"]["beans"]}
    for wrong, why in (("wiring.app.UseCase" in types, "an annotation type is listed as a bean"),
                       ("wiring.app.Checkout" not in types, "a class under the application's stereotype is not a bean")):
        if wrong:
            failures += 1
            print(f"--- {why}")
    # A bean with two names is one bean, and its second name fills a point as its first does.
    by_alias = [point for point in expected["injections"]["injections"] if point["qualifier"] == "aliasMailer"]
    if [(p["resolution"], [c["name"] for c in p["candidates"]]) for p in by_alias] != [("qualified", ["mailer"])]:
        failures += 1
        print(f"--- a qualifier naming a bean's alias does not resolve to that bean: {by_alias}")
    if sum(1 for bean in expected["injections"]["beans"] if bean["type"] == "wiring.app.Mailer") != 1:
        failures += 1
        print("--- the factory's bean is listed once per name")
    seen = {point["resolution"] for point in expected["injections"]["injections"]}
    for missing in sorted(RESOLUTIONS - seen):
        failures += 1
        print(f"--- the expectation no longer holds a point that is {missing}")
    print(f"wiring-e2e: {len(answers) - min(failures, len(answers))} of {len(answers)} answers match; "
          f"{expected['injections']['beanCount']} beans, {expected['injections']['injectionCount']} injection points, "
          f"resolutions {expected['injections']['resolutions']}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
