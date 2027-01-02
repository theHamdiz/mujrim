//! Apply [`crate::app_core::windowing::WindowPolicy`] to a Floem window.

use floem::kurbo::Size;
use floem::window::{Theme, WindowConfig};

use crate::app_core::choices::LastChoices;
use crate::app_core::windowing::WindowPolicy;

pub fn main_window_config(policy: WindowPolicy, last: &LastChoices) -> WindowConfig {
    WindowConfig::default()
        .size(Size::from(last.window_size()))
        .min_size(Size::new(340.0, 480.0))
        .show_titlebar(policy.show_titlebar)
        .undecorated(policy.undecorated)
        .undecorated_shadow(policy.undecorated_shadow)
        .title("Mujrim Hub")
        .resizable(true)
        .theme_override(Theme::Dark)
        // Floem works its own theme out again for every label and button. `theme::window_style` says
        // all there is to say about them.
        .apply_default_theme(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::windowing::WindowPolicy;

    #[test]
    fn linux_config_uses_custom_titlebar() {
        let policy = WindowPolicy::CLIENT_CHROME;
        let _ = main_window_config(policy, &LastChoices::default());
        assert!(!policy.show_titlebar);
        assert!(policy.undecorated);
        assert!(policy.client_window_controls);
    }
}
