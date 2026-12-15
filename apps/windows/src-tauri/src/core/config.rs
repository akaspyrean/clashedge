use crate::config::model::Config;

pub const MAX_GROUP_HOPS: usize = 4;

pub(crate) fn merge_rules(config: Config) -> Config {
    clashedge_core::config::merge_rules(config)
}
