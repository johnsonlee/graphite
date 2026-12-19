//! HTTP endpoint discovery from Spring Web annotations.

use graphite_cypher::CypherResult;
use graphite_storage::{AnyValue, Graph, StrId};
use serde_json::{json, Map, Value as J};

const MAPPING_ANNOTATIONS: [&str; 6] = [
    "org.springframework.web.bind.annotation.RequestMapping",
    "org.springframework.web.bind.annotation.GetMapping",
    "org.springframework.web.bind.annotation.PostMapping",
    "org.springframework.web.bind.annotation.PutMapping",
    "org.springframework.web.bind.annotation.DeleteMapping",
    "org.springframework.web.bind.annotation.PatchMapping",
];

/// Glob matcher supporting `**` (crosses `/`) and `*` (within one segment).
pub fn glob_match(pattern: &str, path: &str) -> bool {
    fn go(p: &[u8], t: &[u8]) -> bool {
        if p.is_empty() {
            return t.is_empty();
        }
        if p[0] == b'*' {
            if let Some(rest) = p.strip_prefix(b"**/") {
                // Zero directories, or a prefix ending at a separator.
                return go(rest, t)
                    || t.iter()
                        .enumerate()
                        .any(|(i, &b)| b == b'/' && go(rest, &t[i + 1..]));
            }
            if let Some(rest) = p.strip_prefix(b"**") {
                return (0..=t.len()).any(|i| go(rest, &t[i..]));
            }
            // `*` stops at a separator.
            for i in 0..=t.len() {
                if t[..i].contains(&b'/') {
                    break;
                }
                if go(&p[1..], &t[i..]) {
                    return true;
                }
            }
            return false;
        }
        if p[0] == b'?' {
            return !t.is_empty() && t[0] != b'/' && go(&p[1..], &t[1..]);
        }
        !t.is_empty() && p[0] == t[0] && go(&p[1..], &t[1..])
    }
    go(pattern.as_bytes(), path.as_bytes())
}

fn string_values(g: &Graph, v: Option<&AnyValue>) -> Vec<String> {
    match v {
        Some(AnyValue::Str(s)) => vec![g.str(*s).to_string()],
        Some(AnyValue::List(items)) => items
            .iter()
            .filter_map(|i| match i {
                AnyValue::Str(s) => Some(g.str(*s).to_string()),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

fn attr<'a>(g: &Graph, attrs: &'a [(StrId, AnyValue)], name: &str) -> Option<&'a AnyValue> {
    attrs
        .iter()
        .find(|(k, _)| g.str(*k) == name)
        .map(|(_, v)| v)
}

/// Paths declared by a mapping annotation; `["/"]` when it declares none.
fn extract_paths(g: &Graph, attrs: &[(StrId, AnyValue)]) -> Vec<String> {
    let mut out = string_values(g, attr(g, attrs, "path"));
    out.extend(string_values(g, attr(g, attrs, "value")));
    if out.is_empty() {
        vec!["/".to_string()]
    } else {
        out
    }
}

fn extract_http_methods(g: &Graph, fqn: &str, attrs: &[(StrId, AnyValue)]) -> Vec<String> {
    let simple = fqn.rsplit('.').next().unwrap_or(fqn);
    match simple {
        "GetMapping" => vec!["GET".into()],
        "PostMapping" => vec!["POST".into()],
        "PutMapping" => vec!["PUT".into()],
        "DeleteMapping" => vec!["DELETE".into()],
        "PatchMapping" => vec!["PATCH".into()],
        _ => {
            let m = string_values(g, attr(g, attrs, "method"));
            if m.is_empty() {
                vec!["REQUEST".into()]
            } else {
                m
            }
        }
    }
}

fn normalize_path(base: &str, method: &str) -> String {
    let b = base.trim().trim_matches('/');
    let m = method.trim().trim_matches('/');
    match (b.is_empty(), m.is_empty()) {
        (true, true) => "/".to_string(),
        (true, false) => format!("/{m}"),
        (false, true) => format!("/{b}"),
        (false, false) => format!("/{b}/{m}"),
    }
}

fn combine_paths(
    bases: &[String],
    methods: &[String],
    limit: usize,
    visit: &mut impl FnMut() -> CypherResult<()>,
) -> CypherResult<Vec<String>> {
    let default = vec!["/".to_string()];
    let bases = if bases.is_empty() { &default } else { bases };
    let methods = if methods.is_empty() {
        &default
    } else {
        methods
    };
    // Every path contributes at least one verb. No path after the first
    // limit distinct paths can enter the final page.
    let mut out = std::collections::BTreeSet::new();
    for b in bases {
        for m in methods {
            visit()?;
            out.insert(normalize_path(b, m));
            if out.len() > limit {
                out.pop_last();
            }
        }
    }
    Ok(out.into_iter().collect())
}

/// Every (method, annotation, path, HTTP verb) combination, sorted by path then verb then signature.
pub fn extract_endpoints(g: &Graph) -> Vec<Map<String, J>> {
    page(g, None, usize::MAX, &mut || Ok(())).expect("unrestricted C4 extraction")
}

/// Keep only the requested prefix in path, verb and signature order. The
/// insertion index preserves the previous stable sort for otherwise equal keys.
pub(crate) fn page(
    g: &Graph,
    class: Option<&str>,
    limit: usize,
    visit: &mut impl FnMut() -> CypherResult<()>,
) -> CypherResult<Vec<Map<String, J>>> {
    visit()?;
    let mut out = std::collections::BTreeMap::new();
    let mut ordinal = 0usize;
    // Most graphs carry no Spring annotations at all. Resolving the mapping names once
    // tells us immediately whether any method can be an endpoint, and lets the per-method
    // loop skip the string formatting and dictionary lookup that dominate this scan.
    let mapping_ids: Vec<StrId> = MAPPING_ANNOTATIONS
        .iter()
        .filter_map(|fqn| g.strings().index_of(fqn).map(|i| i as StrId))
        .collect();
    if mapping_ids.is_empty() {
        return Ok(Vec::new());
    }
    // Group only mapping candidates. Older graphs stored class#name, which cannot
    // identify an overload. New graphs also carry class#name followed by the JVM descriptor.
    let mut annotated: std::collections::HashMap<&str, Vec<_>> = std::collections::HashMap::new();
    for (key, anns) in &g.metadata.member_annotations {
        visit()?;
        if anns.iter().any(|(fqn, _)| mapping_ids.contains(fqn)) {
            let key = g.str(*key);
            annotated
                .entry(key.split_once('(').map_or(key, |(base, _)| base))
                .or_default();
        }
    }
    if annotated.is_empty() {
        return Ok(Vec::new());
    }
    let mut key_buf = String::new();
    for m in g.methods() {
        visit()?;
        let class_name = g.str(m.declaring_class);
        if class.is_some_and(|filter| filter != class_name) {
            continue;
        }
        let method_name = g.str(m.name);
        key_buf.clear();
        key_buf.push_str(class_name);
        key_buf.push('#');
        key_buf.push_str(method_name);
        if let Some(methods) = annotated.get_mut(key_buf.as_str()) {
            methods.push(m);
        }
    }
    let candidates = annotated
        .values()
        .flat_map(|methods| methods.iter().map(|&m| (m, methods.len() == 1)));
    for (m, unique) in candidates {
        visit()?;
        let class_name = g.str(m.declaring_class);
        let method_name = g.str(m.name);
        let exact = format!("{method_name}{}", m.descriptor(g.strings()));
        let exact = g.member_annotations(class_name, &exact);
        // Extensions can also contribute name-only annotations to an unambiguous method.
        let legacy = if unique {
            g.member_annotations(class_name, method_name)
        } else {
            &[]
        };
        let member: Vec<_> = exact
            .iter()
            .chain(
                legacy
                    .iter()
                    .filter(|(name, _)| !exact.iter().any(|(id, _)| id == name)),
            )
            .collect();
        if member.is_empty() {
            continue;
        }
        let class_annotations = g.member_annotations(class_name, "<class>");
        let class_bases: Vec<String> = class_annotations
            .iter()
            .find(|(fqn, _)| g.str(*fqn) == MAPPING_ANNOTATIONS[0])
            .map(|(_, attrs)| extract_paths(g, attrs))
            .unwrap_or_default();
        let mut all_names: Vec<String> =
            member.iter().map(|(f, _)| g.str(*f).to_string()).collect();
        all_names.sort();
        for (fqn_id, attrs) in member {
            let fqn = g.str(*fqn_id);
            if !MAPPING_ANNOTATIONS.contains(&fqn) {
                continue;
            }
            let method_paths = extract_paths(g, attrs);
            let verbs = extract_http_methods(g, fqn, attrs);
            for path in combine_paths(&class_bases, &method_paths, limit, visit)? {
                for verb in &verbs {
                    visit()?;
                    ordinal += 1;
                    let key = (
                        path.clone(),
                        verb.clone(),
                        m.signature(g.strings()),
                        ordinal,
                    );
                    if out.len() == limit {
                        if out.last_key_value().is_none_or(|(last, _)| &key >= last) {
                            continue;
                        }
                        out.pop_last();
                    }
                    let mut e = Map::new();
                    e.insert("class".into(), json!(class_name));
                    e.insert("member".into(), json!(method_name));
                    e.insert("signature".into(), json!(key.2));
                    e.insert("httpMethod".into(), json!(verb));
                    e.insert("path".into(), json!(path));
                    e.insert("annotation".into(), json!(fqn));
                    e.insert("returns".into(), json!(g.str(m.return_type)));
                    e.insert(
                        "parameters".into(),
                        json!(m
                            .parameter_types
                            .iter()
                            .map(|p| g.str(*p))
                            .collect::<Vec<_>>()),
                    );
                    e.insert("annotations".into(), json!(all_names));
                    out.insert(key, e);
                }
            }
        }
    }
    Ok(out.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_double_star_crosses_separators() {
        assert!(glob_match("**", "a/b/c.txt"));
        assert!(glob_match("BOOT-INF/**", "BOOT-INF/classes/x.properties"));
        assert!(glob_match("META-INF/MANIFEST.MF", "META-INF/MANIFEST.MF"));
        assert!(!glob_match("BOOT-INF/**", "WEB-INF/classes/x"));
    }

    #[test]
    fn globstar_slash_consumes_whole_directories() {
        for path in ["config.yml", "app/config.yml", "app/web/config.yml"] {
            assert!(glob_match("**/config.yml", path), "{path}");
        }
        for path in ["myconfig.yml", "app/myconfig.yml", "app/config.yml.bak"] {
            assert!(!glob_match("**/config.yml", path), "{path}");
        }
        assert!(glob_match("app/**/config.yml", "app/config.yml"));
        assert!(glob_match("app/**/config.yml", "app/one/two/config.yml"));
        assert!(!glob_match("app/**/config.yml", "app/one/myconfig.yml"));
        assert!(glob_match("**config.yml", "app/myconfig.yml"));
    }

    #[test]
    fn glob_single_star_stops_at_separator() {
        assert!(glob_match("*.txt", "a.txt"));
        assert!(!glob_match("*.txt", "a/b.txt"));
        assert!(glob_match("a/*.txt", "a/b.txt"));
    }

    #[test]
    fn paths_are_normalized_and_joined() {
        assert_eq!(normalize_path("", ""), "/");
        assert_eq!(normalize_path("/v1/", "/users/"), "/v1/users");
        assert_eq!(normalize_path("", "users"), "/users");
        assert_eq!(normalize_path("v1", ""), "/v1");
    }

    #[test]
    fn endpoint_jobs_bound_paths_and_stop_inside_the_product() {
        let bases = ["z".into(), "a".into()];
        let methods = ["b".into(), "/b/".into(), "a".into()];
        assert_eq!(
            combine_paths(&bases, &methods, 2, &mut || Ok(())).unwrap(),
            ["/a/a", "/a/b"]
        );
        let mut visits = 0;
        let result = combine_paths(&bases, &methods, 1, &mut || {
            visits += 1;
            if visits == 3 {
                return Err(graphite_cypher::CypherError::Cancelled);
            }
            Ok(())
        });
        assert!(matches!(
            result,
            Err(graphite_cypher::CypherError::Cancelled)
        ));
        assert_eq!(visits, 3);
    }

    #[test]
    fn combine_paths_deduplicates() {
        let bases = vec!["/v1".to_string()];
        let methods = vec!["a".to_string(), "a".to_string()];
        assert_eq!(
            combine_paths(&bases, &methods, usize::MAX, &mut || Ok(())).unwrap(),
            vec!["/v1/a"]
        );
        assert_eq!(
            combine_paths(&[], &[], usize::MAX, &mut || Ok(())).unwrap(),
            vec!["/"]
        );
    }
}
