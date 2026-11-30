import subprocess, sys
F='backend/cypher/src/engine/optional_groups.rs'; G='backend/storage/src/graph.rs'
M=[(F,".find(|(name, _)| name.as_str() == key)",".find(|(name, _)| name.as_str() != key)","lookup finds another key",["-p","graphite-cypher","--lib","optional_groups"]),
   (F,"if row.len() > SHORT_ROW {\n        return row.get(key);","if row.len() > SHORT_ROW {\n        return None;","wide row answers nothing",["-p","graphite-cypher","--lib","optional_groups"]),
   (F,"Some(provenance) => {\n                    let mut row = traced.clone();\n                    row[3] = provenance;\n                    row\n                }","Some(_) => plain.clone(),","provenance dropped",["-p","graphite-cypher","--lib","optional_groups"]),
   (F,"self.count(ev, seed, 0)","self.count(ev, seed, 1)","a sink counts one",["-p","graphite-cypher","--lib","optional_groups"]),
   (F,"row[0] = group.graph;\n            row[1] = Value::Node(node);","row[1] = group.graph;\n            row[0] = Value::Node(node);","columns exchanged",["-p","graphite-cypher","--lib","optional_groups"]),
   (F,"let mut traced = plain.clone();\n        traced.insert(INTERNAL_PROVENANCE_KEY.into(), Value::Null);","let mut traced = Row::from([(INTERNAL_PROVENANCE_KEY.into(), Value::Null)]);\n        traced.extend(plain.clone());","provenance first",["-p","graphite-cypher","--lib","optional_groups"]),
   (G,"let len = bytes.len() as u64;\n        Self { bytes, len }","let len = bytes.len() as u64 + 64;\n        Self { bytes, len }","length past the data",["-p","graphite-storage","--lib"]),
   (G,"let len = bytes.len() as u64;\n        Self { bytes, len }","let len = (bytes.len() as u64).saturating_sub(64);\n        Self { bytes, len }","length short of the data",["-p","graphite-storage","--lib"]),
]
for f,a,b,name,args in M:
    s=open(f).read(); assert s.count(a)==1,(name,s.count(a))
    open(f,'w').write(s.replace(a,b))
    try:
        r=subprocess.run(["cargo","test","--locked",*args],capture_output=True,text=True)
        out=r.stdout+r.stderr
        failed=[l for l in out.splitlines() if l.startswith("test ") and l.endswith("FAILED")]
        print(f"{name}: exit {r.returncode}; failed tests {len(failed)}", (failed[:2] if failed else [l for l in out.splitlines() if 'error' in l][:2]))
    finally:
        open(f,'w').write(s)
