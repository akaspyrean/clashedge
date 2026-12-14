// `OperationResult` — the IPC result envelope (T05.1).
//
// Every capability call returns this shape so the frontend can branch on
// structured errors instead of parsing strings.
// Serialization uses serde's internally tagged format: `{"ok": "ok", "value": ...}` / `{"ok": "err", "value": {...error}}`.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::contracts::error::ApplicationError;

/// 业务操作结果：`Ok` 携带载荷，`Err` 携带结构化 [`ApplicationError`]。
/// 序列化形式：`{"ok": "ok", "value": ...}` / `{"ok": "err", "value": {...error}}`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "ok", content = "value", rename_all = "snake_case")]
#[ts(export)]
pub enum OperationResult<T> {
    Ok(T),
    Err(ApplicationError),
}

impl<T> OperationResult<T> {
    pub fn ok(value: T) -> Self {
        Self::Ok(value)
    }

    pub fn err(error: ApplicationError) -> Self {
        Self::Err(error)
    }

    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Ok(_))
    }
}

impl<T, E: Into<ApplicationError>> From<Result<T, E>> for OperationResult<T> {
    fn from(result: Result<T, E>) -> Self {
        match result {
            Ok(value) => Self::Ok(value),
            Err(e) => Self::Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_result_serialization_shape() {
        let ok: OperationResult<u32> = OperationResult::ok(7);
        let json = serde_json::to_value(&ok).unwrap();
        // serde internally tagged enum: variant name "ok" -> "ok"
        assert_eq!(json["ok"], serde_json::json!("ok"));
        assert_eq!(json["value"], serde_json::json!(7));

        let err: OperationResult<u32> =
            OperationResult::err(ApplicationError::unsupported_capability("vpn"));
        let json = serde_json::to_value(&err).unwrap();
        assert_eq!(json["ok"], serde_json::json!("err"));
        assert_eq!(json["value"]["code"], "platform.unsupported_capability");
    }
}
