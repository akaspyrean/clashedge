use crate::util::error::{Error, Result};
use clashedge_core::validate::{
    validate_profile_strict as core_strict, validate_subscription_content as core_content,
    ValidationError,
};

pub(super) fn validate_subscription_content(text: &str) -> Result<()> {
    core_content(text).map_err(|e: ValidationError| Error::Subscription(e.to_string()))
}

/// 必须是字符串、不得重复、不得与内置分组 / mihomo 保留策略重名。
/// 此外必须包含非空 `proxies` 序列；纯 URI-list / 无 proxies 的 YAML 直接拒绝。
pub(super) fn validate_profile_strict(text: &str) -> Result<()> {
    core_strict(text).map_err(|e: ValidationError| Error::Subscription(e.to_string()))
}
