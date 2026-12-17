//! Minimal Prometheus metrics exposition for standalone `tg-mtproto-rss`.

use std::sync::Arc;
use std::time::Instant;

pub struct MetricsRegistry {
    service: String,
    version: String,
    git_sha: String,
    started_at: Instant,
}

impl MetricsRegistry {
    pub fn new(service: &str, version: &str, git_sha: &str) -> Arc<Self> {
        Arc::new(Self {
            service: service.to_string(),
            version: version.to_string(),
            git_sha: git_sha.to_string(),
            started_at: Instant::now(),
        })
    }

    pub fn render_prometheus(&self) -> String {
        let up_secs = self.started_at.elapsed().as_secs();
        format!(
            "# HELP service_up 1 if the service is running\n\
             # TYPE service_up gauge\n\
             service_up{{service=\"{}\",version=\"{}\",git_sha=\"{}\"}} 1\n\
             # HELP service_uptime_seconds Process uptime in seconds\n\
             # TYPE service_uptime_seconds gauge\n\
             service_uptime_seconds{{service=\"{}\"}} {}\n",
            self.service, self.version, self.git_sha, self.service, up_secs
        )
    }
}
