import subprocess
F='backend/cypher/src/semantics.rs'
s0=open(F).read()
i=s0.index("pub fn short_get<"); j=s0.index("pub fn short_get_mut<"); k=s0.index("// ====", j)
get, getmut = s0[i:j], s0[j:k]
M=[("short_get finds another key", get, get.replace('name.as_str() == key','name.as_str() != key')),
   ("short_get: a wide row answers nothing", get, get.replace('return row.get(key);','return None;')),
   ("short_get_mut finds another key", getmut, getmut.replace('name.as_str() == key','name.as_str() != key')),
   ("short_get_mut: a wide row answers nothing", getmut, getmut.replace('return row.get_mut(key);','return None;')),
   ("short_get stops at the first entry", get, get.replace(".find(|(name, _)| name.as_str() == key)",".take(1)\n        .find(|(name, _)| name.as_str() == key)"))]
for name,a,b in M:
    assert a!=b and s0.count(a)==1, name
    open(F,'w').write(s0.replace(a,b))
    try:
        r=subprocess.run(["cargo","test","--locked","-p","graphite-cypher","--lib"],capture_output=True,text=True)
        out=r.stdout+r.stderr
        failed=[l for l in out.splitlines() if l.startswith("test ") and l.endswith("FAILED")]
        print(f"{name}: exit {r.returncode}; failed tests {len(failed)}; first: {failed[0][5:90] if failed else [l for l in out.splitlines() if 'error' in l][:1]}")
    finally:
        open(F,'w').write(s0)
