use panedb_core::TableSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityLanguage {
    TypeScript,
    Rust,
    Go,
    Java,
}

pub fn generate_entity_code(table: &TableSchema, lang: EntityLanguage) -> String {
    let type_name = to_pascal_case(&table.name);
    match lang {
        EntityLanguage::TypeScript => gen_ts(&type_name, table),
        EntityLanguage::Rust => gen_rust(&type_name, table),
        EntityLanguage::Go => gen_go(&type_name, table),
        EntityLanguage::Java => gen_java(&type_name, table),
    }
}

fn gen_ts(name: &str, table: &TableSchema) -> String {
    let mut out = format!("export interface {name} {{\n");
    for col in &table.columns {
        let ts_ty = map_ts_type(&col.data_type);
        let null_suffix = if col.nullable { " | null" } else { "" };
        out.push_str(&format!("  {}: {ts_ty}{null_suffix};\n", col.name));
    }
    out.push('}');
    out
}

fn gen_rust(name: &str, table: &TableSchema) -> String {
    let mut out = String::from("#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]\n");
    out.push_str(&format!("pub struct {name} {{\n"));
    for col in &table.columns {
        let field = to_snake_case(&col.name);
        let base_ty = map_rust_type(&col.data_type);
        let ty = if col.nullable {
            format!("Option<{base_ty}>")
        } else {
            base_ty.to_string()
        };
        if field != col.name {
            out.push_str(&format!("    #[serde(rename = \"{}\")]\n", col.name));
        }
        out.push_str(&format!("    pub {field}: {ty},\n"));
    }
    out.push('}');
    out
}

fn gen_go(name: &str, table: &TableSchema) -> String {
    let mut out = format!("type {name} struct {{\n");
    for col in &table.columns {
        let field = to_pascal_case(&col.name);
        let base_ty = map_go_type(&col.data_type);
        let ty = if col.nullable {
            format!("*{base_ty}")
        } else {
            base_ty.to_string()
        };
        out.push_str(&format!(
            "\t{field} {ty} `json:\"{}\" db:\"{}\"`\n",
            col.name, col.name
        ));
    }
    out.push('}');
    out
}

fn gen_java(name: &str, table: &TableSchema) -> String {
    let mut out = format!("public record {name}(\n");
    for (idx, col) in table.columns.iter().enumerate() {
        let field = to_camel_case(&col.name);
        let ty = map_java_type(&col.data_type);
        let comma = if idx + 1 < table.columns.len() { "," } else { "" };
        out.push_str(&format!("    {ty} {field}{comma}\n"));
    }
    out.push_str(") {}");
    out
}

fn map_ts_type(dt: &str) -> &'static str {
    let lower = dt.to_ascii_lowercase();
    if lower.contains("bool") || lower == "bit(1)" {
        "boolean"
    } else if lower.contains("bigint") || lower.contains("decimal") || lower.contains("numeric") {
        "string"
    } else if lower.contains("int") || lower.contains("float") || lower.contains("double") || lower.contains("real") {
        "number"
    } else if lower.contains("json") {
        "Record<string, unknown>"
    } else {
        "string"
    }
}

fn map_rust_type(dt: &str) -> &'static str {
    let lower = dt.to_ascii_lowercase();
    if lower.contains("bool") {
        "bool"
    } else if lower.contains("bigint") || lower == "int8" {
        "i64"
    } else if lower.contains("smallint") || lower == "int2" {
        "i16"
    } else if lower.contains("int") {
        "i32"
    } else if lower.contains("double") || lower == "float8" {
        "f64"
    } else if lower.contains("float") || lower.contains("real") {
        "f32"
    } else if lower.contains("bytea") || lower.contains("blob") || lower.contains("binary") {
        "Vec<u8>"
    } else if lower.contains("json") {
        "serde_json::Value"
    } else {
        "String"
    }
}

fn map_go_type(dt: &str) -> &'static str {
    let lower = dt.to_ascii_lowercase();
    if lower.contains("bool") {
        "bool"
    } else if lower.contains("bigint") || lower == "int8" {
        "int64"
    } else if lower.contains("int") {
        "int32"
    } else if lower.contains("float") || lower.contains("double") || lower.contains("real") {
        "float64"
    } else if lower.contains("bytea") || lower.contains("blob") || lower.contains("binary") {
        "[]byte"
    } else {
        "string"
    }
}

fn map_java_type(dt: &str) -> &'static str {
    let lower = dt.to_ascii_lowercase();
    if lower.contains("bool") {
        "Boolean"
    } else if lower.contains("bigint") || lower == "int8" {
        "Long"
    } else if lower.contains("int") {
        "Integer"
    } else if lower.contains("decimal") || lower.contains("numeric") {
        "java.math.BigDecimal"
    } else if lower.contains("float") || lower.contains("double") || lower.contains("real") {
        "Double"
    } else if lower.contains("bytea") || lower.contains("blob") || lower.contains("binary") {
        "byte[]"
    } else {
        "String"
    }
}

fn to_pascal_case(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

fn to_camel_case(s: &str) -> String {
    let pascal = to_pascal_case(s);
    let mut chars = pascal.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn to_snake_case(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}
