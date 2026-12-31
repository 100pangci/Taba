use crate::*;
use serde_json::{Value, json};

/// Describe the deployed backend. Per-archive checks (signatures, solid
/// blocks, encryption and volume layout) still apply before any mutation.
pub fn compression_matrix(rar: &Value) -> Value {
    let sdk = engine_support();
    let has = |name: &str| rar.get(name).and_then(Value::as_bool).unwrap_or(false);
    let mut rows = Vec::with_capacity(Format::ALL.len());
    for &format in &Format::ALL {
        let external = format == Format::Rar;
        let caps = format.capabilities(Level::Normal);
        let read = sdk.can_read(format) && (!format.tar_stream() || sdk.can_read(Format::Tar));
        let writer = if external {
            has("create").then_some("rar")
        } else {
            (sdk.can_create(format) && (!format.tar_stream() || sdk.can_create(Format::Tar)))
                .then_some("7z")
        }
        .filter(|_| read && caps.create);
        let create = writer.is_some();
        let repair = matches!(format, Format::Rar | Format::Rar5) && has("repair");
        let algorithms = format.algorithms(Level::Normal);
        let methods: Vec<_> = algorithms
            .iter()
            .filter(|_| create)
            .map(|a| a.name())
            .collect();
        let thread_limit = if !create || format == Format::Tar || external && !has("threads") {
            0
        } else if format == Format::Gzip {
            1
        } else {
            32
        };
        let parameters = json!({
            "level": create && format != Format::Tar,
            "algorithm": methods,
            "dictionary": create && caps.dictionary && (!external || has("dictionary")),
            "threads": thread_limit > 1,
            "thread_limit": thread_limit,
            "solid": create && (format == Format::Seven || external && has("solid")),
            "volumes": create && caps.volumes && (!external || has("volumes")),
            "password": create && (matches!(format, Format::Zip | Format::Seven) || external && has("password")),
            "encrypt_names": create && caps.header_encryption && (!external || has("encrypt_names")),
            "recovery_record": create && external && has("recovery_record"),
            "recovery_volumes": create && external && has("recovery_volumes"),
            "sfx": create && external && has("sfx"),
        });
        rows.push(json!({
            "format": format,
            "read": read,
            "create": create,
            "update": create && caps.delete && sdk.can_update(format),
            "repair": repair,
            "writer": writer,
            "output_extension": create.then_some(format.output_extension()),
            "parameters": parameters,
        }));
    }
    Value::Array(rows)
}
