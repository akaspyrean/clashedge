use crate::util::error::{Error, Result};
use clashedge_core::validate::{
    validate_profile_strict as core_strict, validate_subscription_content as core_content,
    ValidationError,
};

pub(super) fn validate_subscription_content(text: &str) -> Result<()> {
    core_content(text).map_err(|e: ValidationError| Error::Subscription(e.to_string()))
}

/// 严格校验（用于手动创建 / 编辑 profile，以及归一化后的最终文本）：
/// 在 `validate_subscription_content` 之上增加节点名约束——
/// 必须是字符串、不得重复、不得与内置分组 / mihomo 保留策略重名。
/// 这些冲突若放行，会在 mihomo 启动时才以晦涩错误暴露并触发回滚。
/// 此外必须包含非空 `proxies` 序列；纯 URI-list / 无 proxies 的 YAML 直接拒绝。
pub(super) fn validate_profile_strict(text: &str) -> Result<()> {
    core_strict(text).map_err(|e: ValidationError| Error::Subscription(e.to_string()))
}
