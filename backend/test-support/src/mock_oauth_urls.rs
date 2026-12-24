// Beeceptor mock OAuth server; test-only constants pointing at a simulated provider.
pub const MOCK_OAUTH_BASE_URL: &str = "https://oauth-mock.mock.beeceptor.com";

pub fn mock_auth_url() -> String {
    format!("{}/oauth/authorize", MOCK_OAUTH_BASE_URL)
}

pub fn mock_token_url(provider: &str) -> String {
    format!("{}/oauth/token/{}", MOCK_OAUTH_BASE_URL, provider)
}

pub fn mock_userinfo_url(provider: &str) -> String {
    format!("{}/userinfo/{}", MOCK_OAUTH_BASE_URL, provider)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mock_auth_url() {
        let url = mock_auth_url();
        assert_eq!(url, "https://oauth-mock.mock.beeceptor.com/oauth/authorize");
    }

    #[test]
    fn test_mock_token_url() {
        assert_eq!(
            mock_token_url("google"),
            "https://oauth-mock.mock.beeceptor.com/oauth/token/google"
        );
        assert_eq!(
            mock_token_url("github"),
            "https://oauth-mock.mock.beeceptor.com/oauth/token/github"
        );
        assert_eq!(
            mock_token_url("wechat"),
            "https://oauth-mock.mock.beeceptor.com/oauth/token/wechat"
        );
    }

    #[test]
    fn test_mock_userinfo_url() {
        assert_eq!(
            mock_userinfo_url("google"),
            "https://oauth-mock.mock.beeceptor.com/userinfo/google"
        );
        assert_eq!(
            mock_userinfo_url("github"),
            "https://oauth-mock.mock.beeceptor.com/userinfo/github"
        );
        assert_eq!(
            mock_userinfo_url("wechat"),
            "https://oauth-mock.mock.beeceptor.com/userinfo/wechat"
        );
    }
}
