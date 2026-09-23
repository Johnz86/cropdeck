use std::time::Duration;

use ureq::Agent;
use ureq::tls::{TlsConfig, TlsProvider};

const PHASE_TIMEOUT: Duration = Duration::from_secs(30);

#[must_use]
pub fn http_agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .timeout_resolve(Some(PHASE_TIMEOUT))
        .timeout_connect(Some(PHASE_TIMEOUT))
        .timeout_send_request(Some(PHASE_TIMEOUT))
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
        assert_eq!(agent.config().timeouts().connect, Some(PHASE_TIMEOUT));
        assert_eq!(
            agent.config().tls_config().provider(),
            TlsProvider::NativeTls
        );
    }
}
