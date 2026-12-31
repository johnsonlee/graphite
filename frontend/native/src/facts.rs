//! A native symbol has a PC and a name, but no guaranteed source signature.
//! Keep it and its references in the versioned inventory, not in JVM descriptors.
use crate::flow::{Decoder, Event, Value};
use crate::image::Image;
use crate::pcln::{Function, Locations, Table};
use graphite_storage::facts::wire::{
    fact_value::Value as V, FactFamily, FactField, FactIdentity, FactInventory, FactRecord,
    FactRecordRef, FactRole, FactType, FactValue,
};

fn id(name: &str) -> FactIdentity {
    FactIdentity {
        namespace: "go".into(),
        name: name.into(),
        version: 1,
    }
}

fn role(name: &str, kind: FactType) -> FactRole {
    FactRole {
        name: name.into(),
        r#type: kind as i32,
        is_required: true,
        ..Default::default()
    }
}

fn key(name: &str) -> FactRole {
    FactRole {
        is_key: true,
        ..role(name, FactType::String)
    }
}

fn optional(role: FactRole) -> FactRole {
    FactRole {
        is_required: false,
        ..role
    }
}

fn reference(name: &str, family: &str) -> FactRole {
    FactRole {
        target: Some(id(family)),
        ..role(name, FactType::RecordRef)
    }
}

fn family(name: &str, roles: Vec<FactRole>) -> FactFamily {
    let mut dependencies = Vec::new();
    for target in roles.iter().filter_map(|r| r.target.as_ref()) {
        if !dependencies.contains(target) {
            dependencies.push(target.clone());
        }
    }
    FactFamily {
        identity: Some(id(name)),
        roles,
        dependencies,
        ..Default::default()
    }
}

fn field(value: V) -> FactValue {
    FactValue { value: Some(value) }
}

fn record<const N: usize>(values: [Option<V>; N]) -> FactRecord {
    let fields = values
        .into_iter()
        .enumerate()
        .filter_map(|(role, v)| {
            Some(FactField {
                role: role as u32,
                value: Some(field(v?)),
            })
        })
        .collect();
    FactRecord { fields }
}

fn text(s: &str) -> V {
    V::StringValue(s.to_owned())
}

fn address(pc: u64) -> V {
    V::StringValue(format!("0x{pc:x}"))
}

fn function_ref(f: &Function<'_>) -> V {
    named_ref(f.entry, f.name)
}

// As in debug/gosym, the receiver and any instantiated type parameters
// belong to the symbol, even when they contain dots or import paths.
fn package(symbol: &str) -> Option<&str> {
    if symbol.starts_with("type:")
        || symbol.starts_with("go:")
        || symbol.starts_with("type.")
        || symbol.starts_with("go.")
    {
        return None;
    }
    let prefix = symbol.split('[').next()?;
    let base = prefix.rfind('/').map_or(0, |i| i + 1);
    let end = base + prefix[base..].find('.')?;
    (end > base).then_some(&prefix[..end])
}

fn runtime_operation(symbol: &str) -> Option<&'static str> {
    Some(match symbol {
        "runtime.newproc" => "goroutine-start",
        "runtime.deferproc" | "runtime.deferprocStack" => "defer-register",
        "runtime.deferreturn" => "defer-return",
        "runtime.makechan" | "runtime.makechan64" => "channel-make",
        "runtime.chansend1" => "channel-send",
        "runtime.chanrecv1" | "runtime.chanrecv2" => "channel-receive",
        "runtime.closechan" => "channel-close",
        "runtime.selectgo" => "select",
        _ => return None,
    })
}

// Charge every repeated reference and string before copying it. A corrupted
// PC table can associate a single huge name with every short branch or call.
struct Budget(usize);

impl Budget {
    fn charge(&mut self, bytes: usize) -> Result<(), String> {
        self.0 = self
            .0
            .checked_sub(bytes)
            .ok_or("Go fact expansion exceeds input budget")?;
        Ok(())
    }

    fn location(
        &mut self,
        locations: &mut Locations<'_>,
        pc: u64,
    ) -> Result<(Option<V>, Option<V>), String> {
        let Some((path, line)) = locations.location(pc) else {
            return Ok((None, None));
        };
        self.charge(path.len())?;
        Ok((Some(text(path)), Some(V::Int64Value(i64::from(line)))))
    }
}

pub(crate) fn extract(
    image: &Image<'_>,
    table: &Table<'_>,
    digest: &str,
) -> Result<FactInventory, String> {
    use FactType::{Bool, Int64, String as Str};
    let mut binary = family(
        "binary",
        vec![
            key("sha256"),
            role("format", Str),
            role("arch", Str),
            role("go_version", Str),
            optional(role("path", Str)),
        ],
    );
    binary.records.push(record([
        Some(text(digest)),
        Some(text(image.format)),
        Some(text(image.arch)),
        Some(text(image.version)),
        image.path.map(text),
    ]));
    let mut modules = family(
        "module",
        vec![
            role("path", Str),
            optional(role("version", Str)),
            role("main", Bool),
            optional(role("replacement", Str)),
            optional(role("replacement_version", Str)),
        ],
    );
    for m in &image.modules {
        modules.records.push(record([
            Some(text(m.path)),
            m.version.map(text),
            Some(V::BoolValue(m.main)),
            m.replacement.map(text),
            m.replacement_version.map(text),
        ]));
    }
    let mut functions = family(
        "function",
        vec![
            key("entry"),
            key("symbol"),
            role("end", Str),
            optional(role("file", Str)),
            optional(role("line", Int64)),
            role("decoded_end", Str),
            optional(role("package", Str)),
        ],
    );
    let mut calls = family(
        "call-site",
        vec![
            key("pc"),
            reference("caller", "function"),
            role("kind", Str),
            optional(role("target_pc", Str)),
            optional(reference("callee", "function")),
            optional(role("file", Str)),
            optional(role("line", Int64)),
            optional(role("runtime_operation", Str)),
        ],
    );
    let mut branches = family(
        "branch",
        vec![
            key("pc"),
            reference("caller", "function"),
            role("target_pc", Str),
            optional(role("fallthrough", Str)),
        ],
    );
    let mut values = family(
        "call-register",
        vec![
            reference("site", "call-site"),
            role("slot", Int64),
            optional(role("integer", Int64)),
            optional(role("address", Str)),
            optional(role("utf8_candidate", Str)),
        ],
    );
    let decoder = Decoder::new(image.arch)?;
    let index = table.functions();
    // Limit expansion relative to text and metadata, including fixed-size fields.
    let mut budget = Budget((image.text.len() + image.pcln.len()).saturating_mul(64));
    for f in index {
        let mut locations = table.locations(f);
        let (file, line) = budget.location(&mut locations, f.entry)?;
        let end = decoder.scan(image, f, |event| {
            budget.charge(128 + f.name.len())?;
            match event {
                Event::Call {
                    pc,
                    target,
                    registers,
                } => {
                    let (file, line) = budget.location(&mut locations, pc)?;
                    let callee = target.and_then(|t| {
                        let i = index.partition_point(|f| f.entry <= t).checked_sub(1)?;
                        let f = &index[i];
                        (f.entry == t && f.end > t).then_some(f)
                    });
                    if let Some(callee) = callee {
                        budget.charge(callee.name.len())?;
                    }
                    calls.records.push(record([
                        Some(address(pc)),
                        Some(function_ref(f)),
                        Some(text(if target.is_some() {
                            "direct"
                        } else {
                            "indirect"
                        })),
                        target.map(address),
                        callee.map(function_ref),
                        file,
                        line,
                        callee.and_then(|c| runtime_operation(c.name)).map(text),
                    ]));
                    for (i, reg) in registers.iter().enumerate() {
                        let (integer, addr, candidate) = match reg {
                            None => continue,
                            Some(Value::Integer(n)) => (Some(V::Int64Value(*n)), None, None),
                            Some(Value::Address(a)) => {
                                // A pointer followed by a small length can also be a slice.
                                // Never claim that an observed pair proves a Go string argument.
                                let value = match registers.get(i + 1) {
                                    Some(Some(Value::Integer(n @ 1..=4096))) => image
                                        .read(*a, *n as usize)
                                        .and_then(|s| std::str::from_utf8(s).ok())
                                        .filter(|s| !s.contains('\0')),
                                    _ => None,
                                };
                                if let Some(candidate) = value {
                                    budget.charge(candidate.len())?;
                                }
                                (None, Some(address(*a)), value.map(text))
                            }
                        };
                        budget.charge(96)?;
                        values.records.push(record([
                            Some(V::RecordRefValue(FactRecordRef {
                                key: vec![field(address(pc))],
                            })),
                            Some(V::Int64Value(i as i64)),
                            integer,
                            addr,
                            candidate,
                        ]));
                    }
                }
                Event::Branch {
                    pc,
                    target,
                    fallthrough,
                } => {
                    branches.records.push(record([
                        Some(address(pc)),
                        Some(function_ref(f)),
                        Some(address(target)),
                        fallthrough.map(address),
                    ]));
                }
            }
            Ok(())
        })?;
        functions.records.push(record([
            Some(address(f.entry)),
            Some(text(f.name)),
            Some(address(f.end)),
            file,
            line,
            Some(address(end)),
            package(f.name).map(text),
        ]));
    }
    let mut families = vec![binary, modules, functions, calls, branches, values];
    if let Some(types) = crate::types::inspect(image) {
        families.extend(runtime(types));
    }
    Ok(FactInventory {
        contract_version: 2,
        families,
    })
}

// Qualify display names with a link-time address. Aliases can share a PC,
// while identically named types can have different descriptors.
fn named_ref(pc: u64, name: &str) -> V {
    V::RecordRefValue(FactRecordRef {
        key: vec![field(address(pc)), field(text(name))],
    })
}

fn runtime(data: crate::types::Types) -> [FactFamily; 4] {
    use FactType::String as Str;
    let mut types = family("type", vec![key("address"), key("name"), role("kind", Str)]);
    let mut fields = family(
        "field",
        vec![
            reference("owner", "type"),
            role("name", Str),
            role("type", Str),
            optional(role("tag", Str)),
        ],
    );
    let mut implementations = family(
        "implementation",
        vec![
            key("itab"),
            reference("interface", "type"),
            reference("concrete", "type"),
        ],
    );
    let mut methods = family(
        "method",
        vec![
            reference("owner", "type"),
            role("name", Str),
            optional(role("entry", Str)),
        ],
    );
    let names: std::collections::HashMap<_, _> = data
        .types
        .iter()
        .map(|ty| (ty.address, ty.name.as_str()))
        .collect();
    for ty in &data.types {
        types.records.push(record([
            Some(address(ty.address)),
            Some(text(&ty.name)),
            Some(text(&ty.kind)),
        ]));
    }
    for f in data.fields {
        fields.records.push(record([
            Some(named_ref(f.owner, names[&f.owner])),
            Some(text(&f.name)),
            Some(text(&f.ty)),
            f.tag.as_deref().map(text),
        ]));
    }
    for i in data.implementations {
        implementations.records.push(record([
            Some(address(i.address)),
            Some(named_ref(i.interface_address, &i.interface)),
            Some(named_ref(i.concrete_address, &i.concrete)),
        ]));
    }
    for m in data.methods {
        methods.records.push(record([
            Some(named_ref(m.owner_address, &m.owner)),
            Some(text(&m.name)),
            m.entry.map(address),
        ]));
    }
    [types, fields, implementations, methods]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_keep_import_paths_and_exclude_compiler_symbols() {
        assert_eq!(
            package("github.com/a/b.(*T[other.org/c.U]).Run.func1"),
            Some("github.com/a/b")
        );
        assert_eq!(package("main.run.func1"), Some("main"));
        assert_eq!(package("go:buildid"), None);
        assert_eq!(package("type:.eq.main.User"), None);
        assert_eq!(runtime_operation("main.newproc"), None);
    }

    #[test]
    fn repeated_strings_cannot_exhaust_the_input_budget_silently() {
        let mut budget = Budget(128);
        budget.charge(127).unwrap();
        assert!(budget.charge(2).is_err());
    }
}
