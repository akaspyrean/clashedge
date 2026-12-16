#[macro_export]
macro_rules! t {
    ($key:expr) => {
        $crate::i18n::loader::format_message($crate::i18n::loader::default_locale(), $key, None)
    };

    ($locale:expr, $key:expr) => {
        $crate::i18n::loader::format_message($locale, $key, None)
    };

    ($key:expr, $args:expr) => {
        $crate::i18n::loader::format_message(
            $crate::i18n::loader::default_locale(),
            $key,
            Some($args),
        )
    };

    ($locale:expr, $key:expr, $args:expr) => {
        $crate::i18n::loader::format_message($locale, $key, Some($args))
    };
}
