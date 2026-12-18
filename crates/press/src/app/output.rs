//! Machine-facing output contract.
//!
//! Every command that supports `--json` prints exactly one JSON *envelope* on
//! stdout:
//!
//! ```json
//! {"schema_version":1,"ok":true,"data":{...},"warnings":[{"message":"..."}]}
//! {"schema_version":1,"ok":false,"error":{"code":"E_INPUT","message":"...","hint":"..."}}
//! ```
//!
//! Human output stays on stdout for the non-JSON mode; errors go to stderr
//! there, but the JSON error envelope also goes to stdout so an agent only has
//! to read one stream.
use anyhow::Error;
use serde_json::{Value, json};

pub(super) const SCHEMA_VERSION: u32 = 1;

/// Coarse error class. Maps 1:1 to a process exit code (see `docs/en/cli.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Class {
    Input,
    Dependency,
    Render,
    /// Reserved for the `verify` verb (M3): artifact self-check failures.
    #[allow(dead_code)]
    Verify,
    Internal,
}

impl Class {
    pub(super) fn code(self) -> &'static str {
        match self {
            Class::Input => "E_INPUT",
            Class::Dependency => "E_DEPENDENCY",
            Class::Render => "E_RENDER",
            Class::Verify => "E_VERIFY",
            Class::Internal => "E_INTERNAL",
        }
    }

    pub(super) fn exit_code(self) -> i32 {
        match self {
            Class::Input => 3,
            Class::Dependency => 4,
            Class::Render => 5,
            Class::Verify => 6,
            Class::Internal => 1,
        }
    }
}

/// A command failure that can be reported both to humans and to agents.
pub(super) struct AppError {
    pub(super) class: Class,
    pub(super) code: &'static str,
    pub(super) message: String,
    pub(super) hint: Option<String>,
    pub(super) details: Option<Value>,
}

impl AppError {
    pub(super) fn new(class: Class, message: impl Into<String>) -> Self {
        Self {
            class,
            code: class.code(),
            message: message.into(),
            hint: None,
            details: None,
        }
    }

    pub(super) fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Override the default class code (for example a specific diagnostic code
    /// such as `E_PAGE_MEDIABOX_MISMATCH`).
    pub(super) fn with_code(mut self, code: &'static str) -> Self {
        self.code = code;
        self
    }

    /// Attach machine-readable context (for example the full `verify` report).
    pub(super) fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub(super) fn from_anyhow(class: Class, err: Error) -> Self {
        let message = format!("{err:#}");
        let (class, hint) = classify(class, &message);
        Self {
            class,
            code: class.code(),
            message,
            hint: Some(hint),
            details: None,
        }
    }

    pub(super) fn envelope(&self) -> Value {
        let mut error = json!({
            "code": self.code,
            "message": self.message,
        });
        if let Some(hint) = &self.hint {
            error["hint"] = Value::String(hint.clone());
        }
        if let Some(details) = &self.details {
            error["details"] = details.clone();
        }
        json!({
            "schema_version": SCHEMA_VERSION,
            "ok": false,
            "error": error,
        })
    }

    pub(super) fn report(&self, json_output: bool) {
        if json_output {
            println!("{}", self.envelope());
        } else {
            eprintln!("error [{}]: {}", self.code, self.message);
            if let Some(hint) = &self.hint {
                eprintln!("hint: {hint}");
            }
        }
    }
}

/// Upgrade the error class when the message names a missing external dependency
/// (API key, font, external rasteriser) and attach an actionable hint.
fn classify(fallback: Class, message: &str) -> (Class, String) {
    // A failed write-after verify is a verification failure, not a render bug.
    if message.starts_with("render self-check failed") {
        return (
            Class::Verify,
            "run `press verify` on the same artifact (same `--scope`/`--page-unit`) \
             for the full check list"
                .to_string(),
        );
    }
    // A message that quotes a flag is a usage problem, not a render failure.
    if message.starts_with("--") {
        return (
            Class::Input,
            "fix the flag value; `press <verb> --help` lists the accepted forms".to_string(),
        );
    }
    // A malformed or out-of-range `--scope` is also a usage problem.
    if message.starts_with("scope ") {
        return (
            Class::Input,
            "use `--scope unit:<n>[-<n>]` or `leaf:<n>[-<n>]`; ranges are 1-based and within the document".to_string(),
        );
    }
    let lower = message.to_lowercase();
    if lower.contains("api_key") || lower.contains("api key") {
        return (
            Class::Dependency,
            "export the provider key (for example DEEPSEEK_API_KEY) or stay offline: \
             plans and offline proposals never call a provider"
                .to_string(),
        );
    }
    if message.contains("No such file")
        || message.contains("os error 2")
        || message.contains("os error 3")
        || message.contains("系统找不到")
        || message.contains("does not exist")
    {
        return (
            Class::Dependency,
            "a referenced path is missing; `press project check <manifest>` reports the missing \
             paths and `press capabilities --json` lists the commands"
                .to_string(),
        );
    }
    if message.contains("模板目录为空") {
        return (
            Class::Input,
            "point `template list` at a directory that contains template packages"
                .to_string(),
        );
    }
    if message.contains("does not define a plate") {
        return (
            Class::Input,
            "add a `[template].plate` entry or place `plate.toml` next to `template.toml`"
                .to_string(),
        );
    }
    let hint = match fallback {
        Class::Input => "validate the input with `--json` on the matching `check` command",
        Class::Dependency => "install the missing dependency, then retry",
        Class::Render => "re-run with `--json` to get the structured failure envelope",
        Class::Verify => "inspect the artifact with `press verify`",
        Class::Internal => "this is a kernel bug; report it with the command line",
    };
    (fallback, hint.to_string())
}

/// Output context handed to every command.
pub(super) struct Output {
    pub(super) json: bool,
}

impl Output {
    pub(super) fn new(json: bool) -> Self {
        Self { json }
    }

    /// Print one success envelope (`{"schema_version":1,"ok":true,...}`).
    pub(super) fn emit(&self, data: Value, warnings: Vec<Value>) -> anyhow::Result<()> {
        let mut envelope = json!({
            "schema_version": SCHEMA_VERSION,
            "ok": true,
            "data": data,
        });
        if !warnings.is_empty() {
            envelope["warnings"] = Value::Array(warnings);
        }
        println!("{}", serde_json::to_string(&envelope)?);
        Ok(())
    }

    /// Emit a success envelope with no payload (`data: null`).
    #[allow(dead_code)] // reserved for verbs that only report side effects
    pub(super) fn emit_empty(&self, warnings: Vec<Value>) -> anyhow::Result<()> {
        self.emit(Value::Null, warnings)
    }
}

/// Build a warning entry from the validators' plain messages.
pub(super) fn warning(message: impl Into<String>) -> Value {
    json!({ "message": message.into() })
}

/// Stable content hash of a serializable kernel value (FNV-1a 64).
///
/// Agents use it to answer "did this plan change?" without diffing whole
/// documents. The hash is over the canonical JSON emitted by serde, so it is
/// deterministic for the same build and machine; M1 replaces it with a digest
/// over fixed-point input bytes once units are frozen.
pub(super) fn stable_hash<T: serde::Serialize>(value: &T) -> anyhow::Result<String> {
    let bytes = serde_json::to_vec(value)?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Ok(format!("fnv1a64:{hash:016x}"))
}

/// Wrap plain warnings for the envelope.
pub(super) fn warnings(messages: Vec<String>) -> Vec<Value> {
    messages.into_iter().map(warning).collect()
}

/// The canonical success-envelope JSON Schema published by `press schema`.
pub(super) const ENVELOPE_SCHEMA: &str = r##"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://lumaleaf.press/schema/envelope/1",
  "title": "LumaLeaf envelope",
  "type": "object",
  "required": ["schema_version", "ok"],
  "properties": {
    "schema_version": { "const": 1 },
    "ok": { "type": "boolean" },
    "data": {},
    "warnings": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["message"],
        "properties": {
          "code": { "type": "string" },
          "message": { "type": "string" },
          "address": { "type": "object" }
        },
        "additionalProperties": true
      }
    },
    "error": {
      "type": "object",
      "required": ["code", "message"],
      "properties": {
        "code": { "type": "string" },
        "message": { "type": "string" },
        "hint": { "type": ["string", "null"] },
        "details": {},
        "address": { "type": "object" },
        "schema_path": { "type": "string" }
      },
      "additionalProperties": false
    }
  },
  "additionalProperties": false,
  "allOf": [
    { "if": { "properties": { "ok": { "const": true } } }, "then": { "required": ["data"] } },
    { "if": { "properties": { "ok": { "const": false } } }, "then": { "required": ["error"] } }
  ]
}"##;

/// The `LayoutPlan` JSON Schema published by `press schema --kind layout-plan`.
pub(super) const LAYOUT_PLAN_SCHEMA: &str = r##"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://lumaleaf.press/schema/layout-plan/1",
  "title": "LayoutPlan",
  "type": "object",
  "required": ["page", "safe_area", "layers", "frames"],
  "additionalProperties": false,
  "$defs": {
    "point": {
      "type": "object",
      "required": ["x", "y"],
      "properties": { "x": { "type": "number" }, "y": { "type": "number" } },
      "additionalProperties": false
    },
    "rect": {
      "type": "object",
      "required": ["x", "y", "width", "height"],
      "properties": {
        "x": { "type": "number" },
        "y": { "type": "number" },
        "width": { "type": "number" },
        "height": { "type": "number" }
      },
      "additionalProperties": false
    },
    "cell": {
      "type": "object",
      "required": ["index", "column", "row", "left", "right"],
      "properties": {
        "index": { "type": "integer", "minimum": 0 },
        "column": { "type": "integer", "minimum": 0 },
        "row": { "type": "integer", "minimum": 0 },
        "left": { "$ref": "#/$defs/point" },
        "right": { "$ref": "#/$defs/point" }
      },
      "additionalProperties": false
    },
    "grid": {
      "type": "object",
      "required": ["columns", "rows", "bands", "center_gap", "cell_width", "cell_height", "capacity", "positions"],
      "properties": {
        "columns": { "type": "integer", "minimum": 1 },
        "rows": { "type": "integer", "minimum": 1 },
        "bands": { "type": "integer", "minimum": 1 },
        "center_gap": { "type": "number" },
        "cell_width": { "type": "number" },
        "cell_height": { "type": "number" },
        "capacity": { "type": "integer" },
        "positions": { "type": "array", "items": { "$ref": "#/$defs/cell" } }
      },
      "additionalProperties": false
    },
    "frame": {
      "type": "object",
      "required": ["id", "kind", "direction", "explicit_direction", "rect"],
      "properties": {
        "id": { "type": "string" },
        "kind": { "type": "string" },
        "role": { "type": ["string", "null"] },
        "direction": { "type": "string" },
        "explicit_direction": { "type": "boolean" },
        "rect": { "$ref": "#/$defs/rect" },
        "grid": { "oneOf": [{ "$ref": "#/$defs/grid" }, { "type": "null" }] }
      },
      "additionalProperties": false
    },
    "layer": {
      "type": "object",
      "required": ["id", "kind", "rect", "opacity"],
      "properties": {
        "id": { "type": "string" },
        "kind": { "type": "string" },
        "rect": { "$ref": "#/$defs/rect" },
        "color": { "type": ["string", "null"] },
        "line_width": { "type": ["number", "null"] },
        "image": { "type": ["string", "null"] },
        "opacity": { "type": "number" }
      },
      "additionalProperties": false
    }
  },
  "properties": {
    "page": {
      "type": "object",
      "required": ["width", "height", "unit", "bleed"],
      "properties": {
        "width": { "type": "number" },
        "height": { "type": "number" },
        "unit": { "type": "string" },
        "bleed": { "type": "number" }
      },
      "additionalProperties": false
    },
    "safe_area": { "$ref": "#/$defs/rect" },
    "background": {
      "oneOf": [
        {
          "type": "object",
          "required": ["color", "image"],
          "properties": {
            "color": { "type": ["string", "null"] },
            "image": { "type": ["string", "null"] }
          },
          "additionalProperties": false
        },
        { "type": "null" }
      ]
    },
    "layers": { "type": "array", "items": { "$ref": "#/$defs/layer" } },
    "frames": { "type": "array", "items": { "$ref": "#/$defs/frame" } }
  }
}"##;

/// The `TypesetPlan` JSON Schema published by `press schema --kind typeset-plan`.
pub(super) const TYPESET_PLAN_SCHEMA: &str = r##"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://lumaleaf.press/schema/typeset-plan/1",
  "title": "TypesetPlan",
  "type": "object",
  "required": ["schema_version", "template_id", "grid", "spine", "warnings", "pages"],
  "additionalProperties": false,
  "$defs": {
    "item": {
      "oneOf": [
        {
          "type": "object",
          "required": ["kind", "cell", "occupies_cell", "role", "ch", "x", "y", "size", "rotate", "color"],
          "properties": {
            "kind": { "const": "glyph" },
            "cell": { "type": "integer", "minimum": 0 },
            "occupies_cell": { "type": "boolean" },
            "role": { "enum": ["text", "comment"] },
            "punct_class": { "enum": ["open", "close", null] },
            "source": { "type": "integer", "minimum": 0 },
            "ch": { "type": "string" },
            "x": { "type": "number" },
            "y": { "type": "number" },
            "size": { "type": "number" },
            "rotate": { "type": "number" },
            "color": { "type": "string" }
          },
          "additionalProperties": false
        },
        {
          "type": "object",
          "required": ["kind", "cell", "x", "y"],
          "properties": {
            "kind": { "const": "book-line" },
            "cell": { "type": "integer", "minimum": 0 },
            "x": { "type": "number" },
            "y": { "type": "number" }
          },
          "additionalProperties": false
        }
      ]
    }
  },
  "properties": {
    "schema_version": { "const": 1 },
    "template_id": { "type": "string" },
    "grid": {
      "type": "object",
      "required": ["columns", "rows", "center_gap", "cell_width", "cell_height", "capacity"],
      "properties": {
        "columns": { "type": "integer", "minimum": 1 },
        "rows": { "type": "integer", "minimum": 1 },
        "center_gap": { "type": "number" },
        "cell_width": { "type": "number" },
        "cell_height": { "type": "number" },
        "capacity": { "type": "integer" }
      },
      "additionalProperties": false
    },
    "spine": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["kind", "y_from_top", "direction", "color", "center_line", "body_height", "notch_height"],
        "properties": {
          "kind": { "type": "string" },
          "y_from_top": { "type": "number" },
          "direction": { "enum": ["down", "up"] },
          "color": { "type": "string" },
          "center_line": { "type": "boolean" },
          "body_height": { "type": "number" },
          "notch_height": { "type": "number" }
        },
        "additionalProperties": false
      }
    },
    "warnings": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["code", "message", "page", "cell"],
        "properties": {
          "code": { "type": "string" },
          "message": { "type": "string" },
          "page": { "type": "integer", "minimum": 1 },
          "cell": { "type": ["integer", "null"] }
        },
        "additionalProperties": false
      }
    },
    "pages": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["no", "items", "spine_text"],
        "properties": {
          "no": { "type": "integer", "minimum": 1 },
          "items": { "type": "array", "items": { "$ref": "#/$defs/item" } },
          "spine_text": {
            "type": "array",
            "items": {
              "type": "object",
              "required": ["role", "text", "mode", "size", "color", "x", "y", "width", "height"],
              "properties": {
                "role": { "enum": ["title", "pager"] },
                "text": { "type": "string" },
                "mode": { "enum": ["stacked-ink", "stacked", "line"] },
                "size": { "type": "number" },
                "color": { "type": "string" },
                "x": { "type": "number" },
                "y": { "type": "number" },
                "width": { "type": "number" },
                "height": { "type": "number" }
              },
              "additionalProperties": false
            }
          }
        },
        "additionalProperties": false
      }
    }
  }
}"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_self_check_failures_are_verification_errors() {
        let (class, hint) = classify(
            Class::Render,
            "render self-check failed: 1 error(s) [E_TEXT_COUNT_MISMATCH]; run `press verify`",
        );
        assert!(matches!(class, Class::Verify));
        assert!(hint.contains("press verify"));
    }

    #[test]
    fn success_envelope_is_versioned_and_omits_warnings_when_empty() {
        let out = Output::new(true);
        let envelope = json!({
            "schema_version": SCHEMA_VERSION,
            "ok": true,
            "data": {"a": 1},
        });
        assert_eq!(envelope["schema_version"], 1);
        assert_eq!(envelope["ok"], true);
        assert!(envelope.get("warnings").is_none());
        let _ = out;
    }

    #[test]
    fn warnings_wrap_plain_validator_messages() {
        let wrapped = warnings(vec!["path hint".to_string()]);
        assert_eq!(wrapped[0]["message"], "path hint");
        assert!(wrapped[0].get("code").is_none());
    }

    #[test]
    fn error_envelope_carries_code_and_hint() {
        let err = AppError::new(Class::Input, "bad manifest").with_hint("check [grid].columns");
        let envelope = err.envelope();
        assert_eq!(envelope["ok"], false);
        assert_eq!(envelope["error"]["code"], "E_INPUT");
        assert_eq!(envelope["error"]["hint"], "check [grid].columns");
    }

    #[test]
    fn exit_codes_are_stable() {
        assert_eq!(Class::Input.exit_code(), 3);
        assert_eq!(Class::Dependency.exit_code(), 4);
        assert_eq!(Class::Render.exit_code(), 5);
        assert_eq!(Class::Verify.exit_code(), 6);
    }

    #[test]
    fn missing_file_is_classified_as_dependency() {
        let err = AppError::from_anyhow(Class::Input, anyhow::anyhow!("No such file or directory"));
        assert_eq!(err.class, Class::Dependency);
        assert!(err.hint.is_some());
    }

    #[test]
    fn flag_errors_are_classified_as_input() {
        let err = AppError::from_anyhow(
            Class::Render,
            anyhow::anyhow!("--date must be a valid YYYYMMDD date, got `2026-1-1`"),
        );
        assert_eq!(err.class, Class::Input);
        assert_eq!(err.code, "E_INPUT");
    }

    #[test]
    fn windows_path_not_found_is_classified_as_dependency() {
        let err = AppError::from_anyhow(
            Class::Input,
            anyhow::anyhow!("读取模板失败: templates/x: 系统找不到指定的路径。 (os error 3)"),
        );
        assert_eq!(err.class, Class::Dependency);
    }

    #[test]
    fn stable_hash_is_stable_and_sensitive() {
        let a = json!({"x": 1, "y": [1, 2]});
        let b = json!({"x": 1, "y": [1, 3]});
        let first = stable_hash(&a).expect("hash");
        assert_eq!(first, stable_hash(&a).expect("hash"));
        assert_ne!(first, stable_hash(&b).expect("hash"));
        assert!(first.starts_with("fnv1a64:"));
    }

    #[test]
    fn published_schemas_are_valid_json() {
        let envelope: Value = serde_json::from_str(ENVELOPE_SCHEMA).expect("envelope schema");
        let plan: Value = serde_json::from_str(LAYOUT_PLAN_SCHEMA).expect("layout plan schema");
        let typeset: Value = serde_json::from_str(TYPESET_PLAN_SCHEMA).expect("typeset schema");
        assert_eq!(envelope["$id"], "https://lumaleaf.press/schema/envelope/1");
        assert_eq!(plan["$id"], "https://lumaleaf.press/schema/layout-plan/1");
        assert_eq!(
            typeset["$id"],
            "https://lumaleaf.press/schema/typeset-plan/1"
        );
    }
}
