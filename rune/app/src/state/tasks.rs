//! Latest-wins worker handles and the answers they deliver.

use leafbooru_core::models::{Page as CorePage, PostId};
use rune::Latest;

use crate::detail::video::VideoSession;
use crate::model::SourceChoice;

pub(crate) struct SearchAnswer {
    pub(crate) generation: u64,
    pub(crate) query: String,
    pub(crate) result: Result<CorePage, String>,
}

pub(crate) struct MoreAnswer {
    pub(crate) generation: u64,
    pub(crate) result: Result<CorePage, String>,
}

pub(crate) struct DetailAnswer {
    pub(crate) request: u64,
    pub(crate) id: PostId,
    pub(crate) video: bool,
    pub(crate) result: Result<std::path::PathBuf, String>,
}

pub(crate) struct VideoOpenAnswer {
    pub(crate) request: u64,
    pub(crate) id: PostId,
    pub(crate) result: Result<VideoSession, String>,
}

pub(crate) struct AuthAnswer {
    pub(crate) request: u64,
    pub(crate) choice: SourceChoice,
    pub(crate) result: Result<(), String>,
}

pub(crate) struct CacheAnswer {
    pub(crate) bytes: u64,
}

#[derive(Default)]
pub(crate) struct Tasks {
    pub(crate) search: Latest<SearchAnswer>,
    pub(crate) more: Latest<MoreAnswer>,
    pub(crate) detail_latest: Latest<DetailAnswer>,
    pub(crate) video_open: Latest<VideoOpenAnswer>,
    pub(crate) auth: Latest<AuthAnswer>,
    pub(crate) cache_scan: Latest<CacheAnswer>,
}
