pub mod apple;
pub mod discord;
pub mod facebook;
pub mod github;
pub mod google;
pub mod wechat;
pub mod wechat_miniprogram;

pub use apple::AppleOAuthProvider;
pub use discord::DiscordOAuthProvider;
pub use facebook::FacebookOAuthProvider;
pub use github::GitHubOAuthProvider;
pub use google::GoogleOAuthProvider;
// Re-export: the glob `pub use providers::*;` does not auto-promote nested-module free functions.
pub use apple::verify_apple_id_token;
pub use google::verify_google_id_token;
pub use wechat::WeChatOAuthProvider;
pub use wechat_miniprogram::WeChatMiniProgramProvider;
