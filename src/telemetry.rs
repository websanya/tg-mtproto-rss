//! Minimal Prometheus metrics exposition for standalone `tg-mtproto-rss`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

pub struct MetricsRegistry {
    service: String,
    version: String,
    git_sha: String,
    started_at: Instant,
    seeded_posts: AtomicU64,
    ingested_posts: AtomicU64,
}

impl MetricsRegistry {
    pub fn new(service: &str, version: &str, git_sha: &str) -> Arc<Self> {
        Arc::new(Self {
            service: service.to_string(),
            version: version.to_string(),
            git_sha: git_sha.to_string(),
            started_at: Instant::now(),
            seeded_posts: AtomicU64::new(0),
            ingested_posts: AtomicU64::new(0),
        })
    }

    /// Count one post ingested during the cold-start seed.
    pub fn inc_seeded(&self) {
        self.seeded_posts.fetch_add(1, Ordering::Relaxed);
    }

    /// Count one post ingested from the live update stream pump.
    pub fn inc_ingested(&self) {
        self.ingested_posts.fetch_add(1, Ordering::Relaxed);
    }

    pub fn render_prometheus(&self) -> String {
        let up_secs = self.started_at.elapsed().as_secs();
        let seeded = self.seeded_posts.load(Ordering::Relaxed);
        let ingested = self.ingested_posts.load(Ordering::Relaxed);
        format!(
            "# HELP service_up 1 if the service is running\n\
             # TYPE service_up gauge\n\
             service_up{{service=\"{}\",version=\"{}\",git_sha=\"{}\"}} 1\n\
             # HELP service_uptime_seconds Process uptime in seconds\n\
             # TYPE service_uptime_seconds gauge\n\
             service_uptime_seconds{{service=\"{}\"}} {}\n\
             # HELP mtproto_seeded_posts_total Posts ingested during cold-start seeding\n\
             # TYPE mtproto_seeded_posts_total counter\n\
             mtproto_seeded_posts_total {}\n\
             # HELP mtproto_ingested_posts_total Posts ingested from the live update stream\n\
             # TYPE mtproto_ingested_posts_total counter\n\
             mtproto_ingested_posts_total {}\n",
            self.service, self.version, self.git_sha, self.service, up_secs, seeded, ingested
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_render_with_help_and_type() {
        let m = MetricsRegistry::new("svc", "1.2.3", "abc123");
        m.inc_seeded();
        m.inc_seeded();
        m.inc_seeded();
        m.inc_ingested();
        let out = m.render_prometheus();
        assert!(out.contains("# HELP mtproto_seeded_posts_total"));
        assert!(out.contains("# TYPE mtproto_seeded_posts_total counter"));
        assert!(out.contains("mtproto_seeded_posts_total 3\n"));
        assert!(out.contains("# HELP mtproto_ingested_posts_total"));
        assert!(out.contains("# TYPE mtproto_ingested_posts_total counter"));
        assert!(out.contains("mtproto_ingested_posts_total 1\n"));
        // The new counters are scalar: no channel_id label anywhere.
        assert!(!out.contains("channel_id"));
        // Existing gauge metrics still render.
        assert!(out.contains("service_up{service=\"svc\""));
    }
}
