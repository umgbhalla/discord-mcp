use serde_json::Value;

pub(super) fn summary(embed: &Value) -> Option<String> {
    let parts: Vec<&str> = [&embed["title"], &embed["description"]] // M202-M221: embed collapsed to "title: description".
        .into_iter()
        .filter_map(Value::as_str)
        .collect();
    (!parts.is_empty()).then(|| parts.join(": "))
}
