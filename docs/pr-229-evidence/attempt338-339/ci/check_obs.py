"""check_obs.py <evidence.zip> <transitions.rs>: the run's 73 observations against PR229_OBSERVATIONS, row for row."""
import json, re, sys, zipfile
t = json.loads(zipfile.ZipFile(sys.argv[1]).read("results/native/semantic-transitions.json"))
src = open(sys.argv[2]).read()
body = src[src.index("const PR229_OBSERVATIONS"):]
body = body[:body.index("];")]
rows = re.findall(r'\(\s*"([^"]+)",\s*"([0-9a-f]{64})",\s*"([0-9a-f]{64})",\s*"([0-9a-f]{64})",\s*"([0-9a-f]{64})",?\s*\)', body)
got = [(c["observation"]["caseId"], c["observation"]["baseQuerySha256"], c["observation"]["headQuerySha256"],
        c["observation"]["baseResponseSha256"], c["observation"]["headResponseSha256"]) for c in t["cases"]]
print("base identity", t["baseProductIdentity"]); print("head identity", t["headProductIdentity"])
print("cases", len(got), "rows in PR229_OBSERVATIONS", len(rows), "identical row for row:", got == rows)
print("exact", sum(c["exact"] for c in t["cases"]), "not approved:", [c["caseId"] for c in t["cases"] if not c["approved"]], "errors", t["errors"])
