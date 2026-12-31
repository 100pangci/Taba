use crate::*;
use serde_json::{Value, json};

/// Describe the deployed backend. Per-archive checks (signatures, solid
/// blocks, encryption and volume layout) still apply before any mutation.
pub fn compression_matrix(rar: &Value) -> Value {
    let sdk = engine_support();
    let has = |name: &str| rar.get(name).and_then(Value::as_bool).unwrap_or(false);
    Value::Array(Format::ALL.iter().copied().map(|format| {
        let r = format == Format::Rar;
        let caps = format.capabilities(Level::Normal);
        let read = sdk.can_read(format) && (!format.tar_stream() || sdk.can_read(Format::Tar));
        let create = read && caps.create && if r {
            has("create")
        } else {
            sdk.can_create(format) && (!format.tar_stream() || sdk.can_create(Format::Tar))
        };
        let repair = matches!(format, Format::Rar | Format::Rar5) && has("repair");
        let methods:Vec<_> = if create { format.algorithms(Level::Normal).iter().map(|a|a.name()).collect() } else {vec![]};
        let params = json!({
            "level":create && format!=Format::Tar, "algorithm":methods,
            "dictionary":create && caps.dictionary && (!r||has("dictionary")),
            "threads":create && !matches!(format,Format::Tar|Format::Gzip) && (!r||has("threads")),
            "thread_limit":if !create || format==Format::Tar || (r&&!has("threads")){0}else if format==Format::Gzip{1}else{32},
            "solid":create && (format==Format::Seven || r && has("solid")),
            "volumes":create && caps.volumes && (!r || has("volumes")),
            "password":create && (matches!(format,Format::Zip | Format::Seven) || r && has("password")),
            "encrypt_names":create && caps.header_encryption && (!r || has("encrypt_names")),
            "recovery_record":create && r && has("recovery_record"),
            "recovery_volumes":create && r && has("recovery_volumes"),
            "sfx":create && r && has("sfx"),
        });
        json!({
            "format":format, "read":read, "create":create,
            "update":create && caps.delete && sdk.can_update(format), "repair":repair,
            "writer":if !create {None} else if r {Some("rar")} else {Some("7z")},
            "output_extension":create.then_some(format.output_extension()),
            "parameters":params
        })
    }).collect())
}
