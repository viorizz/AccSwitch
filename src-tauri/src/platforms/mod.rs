//! Platform switcher modules. Each platform owns its own add/list/switch/remove
//! flow, composing the shared swap-engine primitives in `crate::switcher`.

#[cfg(feature = "discord")]
pub mod discord;
pub mod epic;
pub mod steam;

/// Serializable account descriptor shared across platforms. Platform-specific
/// fields (e.g. Steam's id64 vs Discord's user id) live in `id`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Account {
    /// Platform-unique account identifier (SteamID64 for Steam, user id for Discord, etc.).
    pub id: String,
    /// Primary display name.
    pub name: String,
    /// Secondary name (account/login name) where distinct from the display name.
    pub account_name: String,
    /// True if this account holds the current active session for its platform.
    pub current: bool,
    /// Human-friendly last-used hint, when known.
    pub last_used: String,
    /// Platform key: "steam" | "epic" | "discord".
    pub platform: &'static str,
}
