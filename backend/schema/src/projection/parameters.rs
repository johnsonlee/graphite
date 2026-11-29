use super::*;

pub(super) struct BindingEvaluator<'a> {
    pub selection: Box<dyn FactSelection + 'a>,
    pub mapping: BTreeMap<String, String>,
}
type Mapping = BTreeMap<String, String>;

fn object(value: &Value) -> Result<&BTreeMap<String, Value>, SchemaError> {
    if let Value::Record(item) = value {
        Ok(item)
    } else {
        Err(invalid("expected typed record in select-map parameters"))
    }
}
fn text(value: Option<&Value>) -> Result<&str, SchemaError> {
    let Some(Value::String(value)) = value else {
        return Err(invalid("expected string in select-map parameters"));
    };
    name(value)?;
    Ok(value)
}
pub(super) fn parse(
    params: &Value,
    fields: &BTreeMap<String, Role>,
) -> Result<(Mapping, Vec<Predicate>), SchemaError> {
    let item = object(params)?;
    let (Some(roles), Some(Value::List(conditions))) = (item.get("roles"), item.get("predicates"))
    else {
        return Err(invalid("select-map requires roles and predicates"));
    };
    let roles = object(roles)?;
    if item.len() != 2 || roles.keys().ne(fields.keys()) {
        return Err(invalid("select-map must bind exactly all published fields"));
    }
    let mapping = roles
        .iter()
        .map(|(k, v)| Ok((k.clone(), text(Some(v))?.to_owned())))
        .collect::<Result<_, SchemaError>>()?;
    let mut predicates = Vec::with_capacity(conditions.len());
    for condition in conditions {
        let condition = object(condition)?;
        let role = text(condition.get("role"))?.to_owned();
        predicates.push(
            match (
                text(condition.get("op"))?,
                condition.len(),
                condition.get("value"),
            ) {
                ("present", 2, None) => Predicate::Present { role },
                ("absent", 2, None) => Predicate::Absent { role },
                ("equals", 3, Some(value)) => Predicate::Equals {
                    role,
                    value: value.clone(),
                },
                _ => return Err(invalid("invalid select-map predicate")),
            },
        );
    }
    Ok((mapping, predicates))
}
pub(super) fn compile<'a>(
    params: &Value,
    projection: &PublishedProjection,
    source: &DefinitionId,
    registry: &'a Registry,
) -> Result<BindingEvaluator<'a>, SchemaError> {
    let (mapping, predicates) = parse(params, &projection.fields)?;
    let definition = registry
        .definition(source)
        .ok_or_else(|| SchemaError::MissingDefinition(source.clone()))?;
    for (key, from) in &mapping {
        let output = &projection.fields[key];
        let input = definition
            .roles
            .get(from)
            .ok_or_else(|| invalid(format!("unknown mapped source role {from}")))?;
        if output.value_type != input.value_type || (output.required && !input.required) {
            return Err(invalid(format!(
                "projection changes type or promises unavailable presence for {key}"
            )));
        }
    }
    let roles = mapping
        .values()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let selection = compile_selection(
        registry,
        Selection {
            definition: source.clone(),
            roles,
            predicates,
        },
    )?;
    Ok(BindingEvaluator {
        selection: Box::new(selection),
        mapping,
    })
}
