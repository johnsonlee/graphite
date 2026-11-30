import subprocess
M=[('backend/cypher/src/semantics.rs',"bytes decide every pair", "Some((&p, &q)) if p.max(q) >= 0xF0 && p.min(q) >= 0xEE => {", "Some((&p, &q)) if false && p.max(q) >= 0xF0 && p.min(q) >= 0xEE => {"),
   ('backend/cypher/src/semantics.rs',"the exception starts above 0xEE", "p.min(q) >= 0xEE", "p.min(q) > 0xEE"),
   ('backend/cypher/src/semantics.rs',"the exception starts above 0xF0", "p.max(q) >= 0xF0", "p.max(q) > 0xF0"),
   ('backend/cypher/src/semantics.rs',"a prefix equals the longer string", "None => x.len().cmp(&y.len()),", "None => Ordering::Equal,"),
   ('backend/cypher/src/semantics.rs',"the differing bytes compare the other way", "Some((p, q)) => p.cmp(q),", "Some((p, q)) => q.cmp(p),"),
   ('backend/cypher/src/engine/pipeline.rs',"a stashed order key is not read", "let v = match crate::semantics::short_get(&r, stash) {", "let v = match crate::semantics::short_get(&r, stash).filter(|_| false) {"),
   ('backend/cypher/src/engine/pipeline.rs',"the stash names are off by one", '''    let stashes: Vec<String> = (0..items.len())
        .map(|i| format!("{ORDER_STASH_PREFIX}{i}"))''', '''    let stashes: Vec<String> = (1..=items.len())
        .map(|i| format!("{ORDER_STASH_PREFIX}{i}"))'''),
   ]
for F,name,a,b in M:
    s0=open(F).read()
    assert a!=b and s0.count(a)==1, (name, s0.count(a))
    open(F,'w').write(s0.replace(a,b))
    try:
        r=subprocess.run(["cargo","test","--locked","-p","graphite-cypher","--lib"],capture_output=True,text=True)
        out=r.stdout+r.stderr
        failed=[l for l in out.splitlines() if l.startswith("test ") and l.endswith("FAILED")]
        print(f"{name}: exit {r.returncode}; failed tests {len(failed)}; first: {failed[0][5:95] if failed else [l for l in out.splitlines() if 'error' in l][:1]}", flush=True)
    finally:
        open(F,'w').write(s0)
