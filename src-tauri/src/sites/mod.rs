pub mod bunkr;
pub mod coomerfans;
pub mod cumst;
pub mod filester;
pub mod goonbox;
pub mod pixeldrain;
pub mod redgifs;
pub mod xfetish;

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use url::Url;

use crate::error::AppResult;
use crate::http_client::HttpSession;
use crate::models::{ExtractionResult, MediaItem};

pub type ItemsCallback = Arc<dyn Fn(Vec<MediaItem>) + Send + Sync>;

#[derive(Clone)]
pub struct ExtractOptions {
    pub include_videos: bool,
    pub include_albums: bool,
    pub max_pages: Option<usize>,
    pub on_items: Option<ItemsCallback>,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            include_videos: true,
            include_albums: true,
            max_pages: None,
            on_items: None,
        }
    }
}

impl ExtractOptions {
    pub fn emit(&self, items: Vec<MediaItem>) {
        if !items.is_empty() {
            if let Some(ref cb) = self.on_items {
                cb(items);
            }
        }
    }
}

#[async_trait]
pub trait SiteExtractor: Send + Sync {
    fn site_id(&self) -> &'static str;

    fn hosts(&self) -> &'static [&'static str] {
        &[]
    }

    fn can_handle(&self, url: &str) -> bool {
        let Ok(parsed) = Url::parse(url.trim()) else {
            return false;
        };
        let Some(host) = parsed.host_str() else {
            return false;
        };
        let host_l = host.to_ascii_lowercase();
        self.hosts()
            .iter()
            .any(|h| host_l == *h || host_l.ends_with(&format!(".{h}")))
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult>;

    async fn refresh_item(&self, item: &mut MediaItem, session: &HttpSession) -> AppResult<String>;
}

fn registry() -> &'static Vec<Arc<dyn SiteExtractor>> {
    static EXTRACTORS: OnceLock<Vec<Arc<dyn SiteExtractor>>> = OnceLock::new();
    EXTRACTORS.get_or_init(|| {
        vec![
            Arc::new(xfetish::XFetishExtractor),
            Arc::new(xfetish::XVideoExtractor),
            Arc::new(xfetish::XMegaDriveExtractor),
            Arc::new(cumst::CumStExtractor),
            Arc::new(coomerfans::CoomerfansExtractor),
            Arc::new(redgifs::RedGifsExtractor::new()),
            Arc::new(bunkr::BunkrExtractor::new()),
            Arc::new(filester::FilesterExtractor),
            Arc::new(goonbox::GoonboxExtractor),
            Arc::new(pixeldrain::PixeldrainExtractor),
        ]
    })
}

pub fn find_extractor(url: &str) -> Option<Arc<dyn SiteExtractor>> {
    registry()
        .iter()
        .find(|ex| ex.can_handle(url))
        .map(Arc::clone)
}

pub fn all_extractors() -> Vec<Arc<dyn SiteExtractor>> {
    registry().clone()
}
