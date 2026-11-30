import subprocess
F='backend/cypher/src/engine/pipeline.rs'
s0=open(F).read()
M=[("a bare aggregate takes the next aggregate's value", "(true, Some(ai)) => finished[ai].clone(),", "(true, Some(ai)) => finished[(ai + 1) % finished.len()].clone(),"),
   ("the scope is never built", "        if self.needs_scope {\n            scope = acc.first_row.clone();", "        if false {\n            scope = acc.first_row.clone();"),
   ("the scope omits the aggregates", "            scope.extend(\n                self.placeholders\n                    .iter()\n                    .cloned()\n                    .zip(finished.iter().cloned()),\n            );", ""),
   ("an ORDER BY key outside the columns is not stashed", "        if let Some(order) = self.stash_order {\n            scope.extend", "        if let Some(order) = self.stash_order.filter(|_| false) {\n            scope.extend"),
   ("the stash scope omits the output row", "            scope.extend(row.iter().map(|(key, value)| (key.clone(), value.clone())));\n            stash_order_values(ev, &scope, &mut row, Some(order), self.columns)?;", "            stash_order_values(ev, &scope, &mut row, Some(order), self.columns)?;"),
   ("the provenance is dropped", "            row[self.provenance_slot] = provenance;", "            let _ = provenance;"),
   ("an untraced group gets the provenance key", "            None => self.plain.clone(),", "            None => self.traced.clone(),"),
   ("a column named twice gets two slots", "            .map(|column| plain.insert_full(column.clone(), Value::Null).0)", "            .enumerate()\n            .map(|(at, column)| plain.insert_full(format!(\"{column}{}\", \"\\u{1}\".repeat(at)), Value::Null).0)"),
   ("every first row is kept, whatever its provenance", "indexmap::map::Entry::Vacant(entry) if provenance_in_order(&row) => {", "indexmap::map::Entry::Vacant(entry) if true => {"),
   ("a later row's provenance is not merged", "                    push(&mut acc.agg_states)?;\n                    merge_provenance(&mut acc.first_row, &row);\n                }\n                // A group's first row", "                    push(&mut acc.agg_states)?;\n                }\n                // A group's first row"),
   ("the first row is not aggregated", "                    let mut agg_states = plan.states();\n                    push(&mut agg_states)?;", "                    let mut agg_states = plan.states();"),
   ("provenance_in_order accepts a repeated id", "pair[0].as_str() < pair[1].as_str()", "pair[0].as_str() <= pair[1].as_str()"),
   ("provenance_in_order accepts a list of anything", "            ids.iter().all(|id| matches!(id, Value::Str(_)))\n                && ", "            "),
   ("group keys are read in reverse", "        let mut group_values = acc.group_values.into_iter();", "        let mut group_values = acc.group_values.into_iter().rev();"),
   ]
import sys
for name,a,b in [m for m in M if len(sys.argv)<2 or sys.argv[1] in m[0]]:
    assert a!=b and s0.count(a)==1, (name, s0.count(a))
    open(F,'w').write(s0.replace(a,b))
    try:
        r=subprocess.run(["cargo","test","--locked","-p","graphite-cypher","--lib"],capture_output=True,text=True)
        out=r.stdout+r.stderr
        failed=[l for l in out.splitlines() if l.startswith("test ") and l.endswith("FAILED")]
        print(f"{name}: exit {r.returncode}; failed tests {len(failed)}; first: {failed[0][5:95] if failed else [l for l in out.splitlines() if 'error' in l][:1]}", flush=True)
    finally:
        open(F,'w').write(s0)
