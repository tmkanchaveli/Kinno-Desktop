use super::*;

/// The desktop getSettings result is an array of header, info, text,
/// select and toggle rows. Never interpret a returned label as markup.
pub(super) fn parse(raw: &str) -> Result<Vec<Field>> {
    if raw.len() > MAX_SETTINGS {
        return Err(LIMIT.into());
    }
    let rows: Vec<Value> = serde_json::from_str(raw).map_err(|_| BAD_SCHEMA)?;
    if rows.len() > 64 {
        return Err(BAD_SCHEMA.into());
    }
    let mut seen = BTreeSet::new();
    let mut fields = Vec::new();
    for row in rows {
        if !row.is_object() {
            return Err(BAD_SCHEMA.into());
        }
        let kind: FieldKind =
            serde_json::from_value(row.get("type").cloned().unwrap_or_else(|| json!("info")))
                .map_err(|_| BAD_SCHEMA)?;
        let key = field_text(&row["key"], 96)?;
        let active = matches!(
            kind,
            FieldKind::Text | FieldKind::Select | FieldKind::Toggle
        );
        if active
            && (key.is_empty()
                || matches!(key.as_str(), "__proto__" | "prototype" | "constructor")
                || !seen.insert(key.clone()))
        {
            return Err(BAD_SCHEMA.into());
        }
        let label = field_text(&row["label"], 320)?;
        let description = field_text(&row["description"], 1024)?;
        if label.is_empty() && (active || description.is_empty()) {
            return Err(BAD_SCHEMA.into());
        }
        let password = match &row["isPassword"] {
            Value::Null => false,
            Value::Bool(v) => *v,
            _ => return Err(BAD_SCHEMA.into()),
        };
        if password && kind != FieldKind::Text {
            return Err(BAD_SCHEMA.into());
        }
        let mut options = vec![];
        if kind == FieldKind::Select {
            let entries = row["options"]
                .as_array()
                .filter(|a| !a.is_empty() && a.len() <= 100)
                .ok_or(BAD_SCHEMA)?;
            let mut values = BTreeSet::new();
            for item in entries {
                let name = field_text(&item["label"], 160)?;
                let value = match &item["value"] {
                    Value::String(_) => field_text(&item["value"], 512)?,
                    Value::Number(n) => n.to_string(),
                    _ => return Err(BAD_SCHEMA.into()),
                };
                if name.is_empty() || !values.insert(value.clone()) {
                    return Err(BAD_SCHEMA.into());
                }
                options.push((name, value));
            }
        }
        let default = match kind {
            FieldKind::Toggle => match &row["defaultValue"] {
                Value::Null => false.into(),
                Value::Bool(v) => (*v).into(),
                _ => return Err(BAD_SCHEMA.into()),
            },
            FieldKind::Select if !row["defaultValue"].is_null() => {
                let v = match &row["defaultValue"] {
                    Value::Number(n) => n.to_string(),
                    _ => field_text(&row["defaultValue"], 512)?,
                };
                if !options.iter().any(|(_, k)| k == &v) {
                    return Err(BAD_SCHEMA.into());
                }
                v.into()
            }
            FieldKind::Text if !password => field_text(&row["defaultValue"], 2048)?.into(),
            _ => Value::Null,
        };
        fields.push(Field {
            kind,
            key,
            label,
            description,
            password,
            options,
            default,
        })
    }
    Ok(fields)
}

fn field_text(v: &Value, max: usize) -> Result<String> {
    let s = match v {
        Value::Null => "",
        Value::String(s) => s.trim(),
        _ => return Err(BAD_SCHEMA.into()),
    };
    if s.len() > max || s.chars().any(|c| c.is_control() && c != '\n') {
        return Err(BAD_SCHEMA.into());
    }
    Ok(s.into())
}

pub(super) fn validate(schema: &[Field], values: &Value) -> Result<Value> {
    if values.to_string().len() > MAX_SETTINGS {
        return Err(LIMIT.into());
    }
    let entries = values.as_object().ok_or(BAD_VALUE)?;
    for (key, value) in entries {
        let field = schema.iter().find(|f| f.key == *key).ok_or(BAD_VALUE)?;
        let ok = match field.kind {
            FieldKind::Text => value
                .as_str()
                .is_some_and(|s| s.len() <= 4096 && !s.chars().any(char::is_control)),
            FieldKind::Select => value
                .as_str()
                .is_some_and(|s| field.options.iter().any(|(_, v)| s == v)),
            FieldKind::Toggle => value.is_boolean(),
            _ => false,
        };
        if !ok {
            return Err(BAD_VALUE.into());
        }
    }
    Ok(values.clone())
}
