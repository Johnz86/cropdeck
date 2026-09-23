use ureq::Agent;
use ureq::tls::{TlsConfig, TlsProvider};

#[must_use]
pub fn http_agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .build(),
        )
        .build()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_reports_statuses_instead_of_failing() {
        let agent = http_agent();

        assert!(!agent.config().http_status_as_error());
        assert_eq!(
            agent.config().tls_config().provider(),
            TlsProvider::NativeTls
        );
    }
}
